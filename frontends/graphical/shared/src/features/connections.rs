//! Account transport and mutation ownership. Forms submit intent, not RPCs.
use crate::features::provider_catalog::state::{
    provider_account_from_auth, ProviderAccount, ProviderAccountStatus,
};
use crate::models::AppState;
use dioxus::{
    core::{current_scope_id, Runtime},
    prelude::*,
};
use kanto_client::{
    connection::ClientError,
    providers::{ProviderAccountsConnection, ProviderCatalogConnection},
};
use kanto_contracts::providers::{accounts::*, usage::ProviderUsageView};
use std::{collections::BTreeMap, future::Future};

use super::session::{Connection, Endpoint};

#[derive(Clone)]
struct Services {
    endpoint: Result<Endpoint, ClientError>,
    owner: ScopeId,
}

pub(crate) fn provide() {
    let Connection {
        endpoint, owner, ..
    } = consume_context::<Connection>();
    use_context_provider(|| Services { endpoint, owner });
}

#[derive(Clone)]
pub(crate) struct Operation {
    services: Services,
    authority: super::run_view::Source,
    app: Signal<AppState>,
    view: View,
}
#[derive(Clone, PartialEq)]
struct View {
    chat: usize,
    attachments: u64,
    project_pin: Option<usize>,
    account_generation: crate::features::draft::Edit,
    model_generation: crate::features::draft::Edit,
    account: Option<String>,
    project: Option<String>,
}
fn view(app: &AppState) -> View {
    View {
        chat: app.chat.selected_chat,
        attachments: app.chat.attachment_epoch,
        project_pin: app.chat.pinned_project_id,
        account_generation: app.auth.selection_epoch.clone(),
        model_generation: app.runtime.selection_epoch.clone(),
        account: app.auth.active_account_id.clone(),
        project: app.projects.selected_id.clone(),
    }
}
/// Allocate the ID of a new account operation before sending it.
pub(crate) fn new_account_operation_id() -> Result<String, ClientError> {
    #[cfg(target_arch = "wasm32")]
    {
        crate::platform::submission_identity::nonce().map_err(|_| ClientError::InvalidResponse)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        Ok(
            kanto_frontend_shared::presentation::provider_accounts::operation_id(
                crate::platform::clock::now_nanos(),
            ),
        )
    }
}

/// Must run synchronously in the event handler, before spawning/awaiting.
pub(crate) fn capture(app: Signal<AppState>) -> Operation {
    let services = try_consume_context::<Services>().unwrap_or(Services {
        endpoint: Err(ClientError::Unauthorized),
        owner: current_scope_id(),
    });
    Operation {
        services,
        authority: super::run_view::capture(app),
        app,
        view: view(&app.peek()),
    }
}
impl Operation {
    fn current(&self) -> bool {
        self.authority.root_current()
            && self.authority.authority_current()
            && self
                .authority
                .identity()
                .is_some_and(super::session::OwnerIdentity::is_valid)
            && self.app.try_peek().is_ok_and(|app| view(&app) == self.view)
    }
    /// Private lifecycle helper, not an exposed arbitrary RPC dispatcher. The
    /// root owns the request even if the form drops its receiver on navigation.
    fn run<T: 'static, F: Future<Output = Result<T, ClientError>> + 'static>(
        &self,
        request: impl FnOnce(Endpoint) -> F + 'static,
        project: impl FnOnce(&mut AppState, &T) -> Result<(), ClientError> + 'static,
    ) -> impl Future<Output = Result<T, ClientError>> + 'static {
        let source = self.clone();
        let (send, receive) = futures_channel::oneshot::channel();
        Runtime::current().spawn(self.services.owner, async move {
            let result = async {
                if !source.current() {
                    return Err(ClientError::StaleContext);
                }
                source.authority.revalidate().await?;
                if !source.current() {
                    return Err(ClientError::StaleContext);
                }
                let endpoint = source.services.endpoint.clone()?;
                let result = request(endpoint).await;
                // Losing proof after dispatch is uncertainty, not a definite
                // refusal or permission to repeat a credential/OAuth effect.
                source
                    .authority
                    .revalidate()
                    .await
                    .map_err(|_| ClientError::StaleContext)?;
                result
            }
            .await;
            let result = if source.current() {
                result.and_then(|value| {
                    let mut app = source.app;
                    app.with_mut(|app| project(app, &value))?;
                    Ok(value)
                })
            } else {
                Err(ClientError::StaleContext)
            };
            let delivered_view = source.app.try_peek().ok().map(|app| view(&app));
            let _ = send.send((result, delivered_view));
        });
        let app = self.app;
        let authority = self.authority.clone();
        async move {
            let (result, delivered_view) = receive.await.map_err(|_| ClientError::StaleContext)?;
            if !authority.root_current()
                || !authority.authority_current()
                || app.try_peek().ok().map(|app| view(&app)) != delivered_view
                || delivered_view.is_none()
            {
                return Err(ClientError::StaleContext);
            }
            result
        }
    }
    pub fn connect(
        &self,
        request: ConnectProviderAccountRequest,
    ) -> impl Future<Output = Result<ProviderAccountView, ClientError>> + 'static {
        let receipt = self.run(
            |c| async move {
                let account = c.connect_provider_account(request).await?;
                // Connect already performed discovery. Read that exact account's
                // canonical observation, not another provider-wide refresh.
                let catalog = c.list_provider_models(account.provider_id.clone(), account.id.clone()).await;
                Ok((account, catalog))
            },
            |app, (account, catalog)| {
                upsert(app, account);
                match catalog {
                    Ok(catalog) => crate::features::provider_catalog::selection::publish_catalog(app, catalog.clone()),
                    Err(error) => app.settings.error = Some(format!("Connected, but couldn't load models: {error}. Refresh the account to try again.")),
                }
                Ok(())
            },
        );
        // A later read failure cannot turn an acknowledged connection into a
        // failed connect (or provoke credential resubmission).
        async move { receipt.await.map(|(account, _)| account) }
    }
    pub fn update(
        &self,
        request: UpdateProviderAccountRequest,
    ) -> impl Future<Output = Result<ProviderAccountView, ClientError>> + 'static {
        self.run(
            |c| async move { c.update_provider_account(request).await },
            |app, account| {
                upsert(app, account);
                Ok(())
            },
        )
    }
    pub fn delete(
        &self,
        provider: String,
        account: String,
    ) -> impl Future<Output = Result<(), ClientError>> + 'static {
        let key = (provider.clone(), account.clone());
        self.run(
            |c| async move {
                c.delete_provider_account(provider, account)
                    .await
                    .map(|_| ())
            },
            move |app, _| {
                app.auth
                    .accounts
                    .retain(|a| a.provider_id != key.0 || a.id != key.1);
                app.auth.selection_epoch = Default::default();
                app.account_catalogs.remove(&key);
                // An explicit account/model pin remains unavailable, never substituted.
                Ok(())
            },
        )
    }
    /// Revision/journal reads for retained effect owners. These do not publish
    /// account lists or advance this capture's selection epoch underneath it.
    pub fn account_revision(
        &self,
        provider: String,
        account: String,
    ) -> impl Future<Output = Result<ProviderAccountView, ClientError>> + 'static {
        self.run(
            |c| async move {
                c.list_provider_accounts(provider.clone())
                    .await?
                    .into_iter()
                    .find(|row| row.provider_id == provider && row.id == account)
                    .ok_or(ClientError::InvalidResponse)
            },
            |_, _| Ok(()),
        )
    }
    pub fn pending_account_operations(
        &self,
    ) -> impl Future<Output = Result<AccountOperationPage, ClientError>> + 'static {
        self.run(
            |c| async move { c.pending_provider_account_operations().await },
            |_, _| Ok(()),
        )
    }
    pub fn account_operation(
        &self,
        id: String,
    ) -> impl Future<Output = Result<AccountOperationView, ClientError>> + 'static {
        read_account_operation(self.authority.clone(), id)
    }
    pub fn accounts(
        &self,
        provider: String,
    ) -> impl Future<Output = Result<Vec<ProviderAccountView>, ClientError>> + 'static {
        let captured = self
            .app
            .try_peek()
            .map(|app| {
                provider_roster(&app, &provider)
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .map_err(|_| ClientError::StaleContext);
        let scope = provider.clone();
        self.run(
            |c| async move { c.list_provider_accounts(provider).await },
            move |app, accounts| replace_roster(app, &scope, &captured?, accounts),
        )
    }
    pub fn exported_tools(
        &self,
    ) -> impl Future<
        Output = Result<
            Vec<kanto_contracts::providers::tools::ExportedToolBindingView>,
            ClientError,
        >,
    > + 'static {
        self.run(|c| async move { c.exported_tools().await }, |_, _| Ok(()))
    }
    pub fn update_exported_tool(
        &self,
        request: kanto_contracts::providers::tools::UpdateExportedToolBindingRequest,
    ) -> impl Future<
        Output = Result<kanto_contracts::providers::tools::ExportedToolBindingView, ClientError>,
    > + 'static {
        self.run(
            |c| async move { c.update_exported_tool(request).await },
            |_, _| Ok(()),
        )
    }
    pub fn catalog(
        &self,
        provider: String,
        account: String,
    ) -> impl Future<Output = Result<kanto_contracts::providers::catalog::AccountCatalog, ClientError>>
           + 'static {
        self.run(
            move |c| async move { c.list_provider_models(provider, account).await },
            |_, _| Ok(()),
        )
    }
    pub fn claim(
        &self,
        provider: String,
        account: String,
    ) -> impl Future<Output = Result<Result<(), ClientError>, ClientError>> + 'static {
        let owner = super::settings_services::RequestOwner::machine(self.authority.clone());
        let request_owner = owner.clone();
        let mut app = self.app;
        let (send, receive) = futures_channel::oneshot::channel();
        owner.spawn(async move {
            let result = async {
                request_owner.revalidate().await?;
                let endpoint = request_owner.endpoint()?.clone();
                let claimed = endpoint
                    .claim_provider_account(provider.clone(), account.clone())
                    .await;
                request_owner
                    .revalidate()
                    .await
                    .map_err(|_| ClientError::StaleContext)?;
                claimed?;
                if let Some(row) = app.write().auth.accounts.iter_mut().find(|row| {
                    row.provider_id == provider
                        && row.id == account
                        && row.status == ProviderAccountStatus::ClaimRequired
                }) {
                    // The claim is final. Only the roster can make this account ready.
                    row.status = ProviderAccountStatus::Claimed;
                }

                let captured = provider_roster(&app.peek(), &provider)
                    .cloned()
                    .collect::<Vec<_>>();
                let roster = async {
                    let accounts = endpoint.list_provider_accounts(provider.clone()).await?;
                    request_owner.revalidate().await?;
                    app.with_mut(|app| replace_roster(app, &provider, &captured, &accounts))
                }
                .await;
                Ok(roster)
            }
            .await;
            let _ = send.send(result);
        });
        async move {
            let result = receive.await.map_err(|_| ClientError::StaleContext)?;
            if !owner.current() {
                return Err(ClientError::StaleContext);
            }
            result
        }
    }
    pub fn selection(
        &self,
        provider: String,
    ) -> impl Future<
        Output = Result<
            crate::features::provider_catalog::selection::PersistedSelectionResponses,
            ClientError,
        >,
    > + 'static {
        let selected = self.app.peek().auth.active_account_id.clone();
        self.run(
            move |c| async move {
                crate::features::provider_catalog::selection::fetch_selection(
                    &c, &provider, selected,
                )
                .await
            },
            |app, responses| {
                crate::features::provider_catalog::selection::apply_responses(
                    app,
                    responses.clone(),
                );
                Ok(())
            },
        )
    }
    pub fn usage(
        &self,
        provider: String,
        account: String,
    ) -> impl Future<Output = Result<ProviderUsageView, ClientError>> + 'static {
        self.run(
            |c| async move { c.load_provider_usage(provider, account).await },
            |_, _| Ok(()),
        )
    }
    /// Record the original at dispatch. The exact ACK can release it even if
    /// the picker view changes; it cannot publish a catalog into that view.
    pub fn observe_account(
        &self,
        request: RefreshProviderAccountRequest,
        dispatch: impl FnOnce() -> bool + 'static,
    ) -> impl Future<Output = Result<AccountRefreshView, ClientError>> + 'static {
        let source = self.clone();
        let (send, receive) = futures_channel::oneshot::channel();
        Runtime::current().spawn(self.services.owner, async move {
            let result = async {
                source.authority.revalidate().await?;
                let endpoint = source.services.endpoint.as_ref().map_err(Clone::clone)?;
                if !source.current() || !dispatch() {
                    return Err(ClientError::StaleContext);
                }
                endpoint.refresh_provider_account(request).await
            }
            .await;
            let _ = send.send(result);
        });
        async move { receive.await.map_err(|_| ClientError::StaleContext)? }
    }
    pub fn refresh(
        &self,
        request: RefreshProviderAccountRequest,
    ) -> impl Future<Output = Result<AccountRefreshView, ClientError>> + 'static {
        let receipt = self.run(
            |c| async move {
                let view = c.refresh_provider_account(request).await?;
                let catalog = c
                    .list_provider_models(
                        view.usage.provider_id.clone(),
                        view.usage.account_id.clone(),
                    )
                    .await;
                Ok((view, catalog))
            },
            |app, (_, catalog)| {
                if let Ok(catalog) = catalog {
                    crate::features::provider_catalog::selection::publish_catalog(
                        app,
                        catalog.clone(),
                    );
                }
                // A metadata refresh cannot fill blank models on disabled agent
                // profiles or rewrite any composer/default selection.
                Ok(())
            },
        );
        async move { receipt.await.map(|(usage, _)| usage) }
    }
    pub fn oauth_start(
        &self,
        request: OAuthStartIntent,
    ) -> impl Future<Output = Result<OAuthAttemptView, ClientError>> + 'static {
        self.run(
            move |c| async move { c.start_provider_oauth(request).await },
            |_, _| Ok(()),
        )
    }
    pub fn oauth_status(
        &self,
        attempt: String,
    ) -> impl Future<Output = Result<OAuthAttemptView, ClientError>> + 'static {
        read_oauth_status(self.authority.clone(), attempt)
    }
    pub fn oauth_redirect(
        &self,
        attempt: String,
        redirect: String,
    ) -> impl Future<Output = Result<(), ClientError>> + 'static {
        self.run(
            |c| async move { c.submit_provider_oauth_redirect(attempt, redirect).await },
            |_, _| Ok(()),
        )
    }
}
/// Exact original status routes, not an effect dispatcher or replacement
/// connection. Retired roots may inspect receipts while their original caller
/// remains authenticated; changed callers must use their own verified read owner.
pub(crate) async fn read_account_operation(
    source: super::run_view::Source,
    id: String,
) -> Result<AccountOperationView, ClientError> {
    source.revalidate_retained().await?;
    let receipt = source
        .retained_endpoint()?
        .provider_account_operation_status(id.clone())
        .await?;
    source.revalidate_retained().await?;
    if receipt.id != id {
        return Err(ClientError::InvalidResponse);
    }
    Ok(receipt)
}
pub(crate) async fn read_oauth_status(
    source: super::run_view::Source,
    id: String,
) -> Result<OAuthAttemptView, ClientError> {
    source.revalidate_retained().await?;
    let receipt = source
        .retained_endpoint()?
        .provider_oauth_status(id.clone())
        .await?;
    source.revalidate_retained().await?;
    if receipt.id != id {
        return Err(ClientError::InvalidResponse);
    }
    Ok(receipt)
}
/// Read only the allocated account under the independently verified ORIGINAL
/// caller. A terminal status is not a metadata/read grant. This never projects
/// an account list, selects an account or renews the retired effect owner.
pub(crate) async fn read_original_account(
    source: super::run_view::Source,
    provider: String,
    id: String,
) -> Result<ProviderAccountView, ClientError> {
    if provider.is_empty() || id.is_empty() {
        return Err(ClientError::InvalidRequest);
    }
    source.revalidate_retained().await?;
    let rows = source
        .retained_endpoint()?
        .list_provider_accounts(provider.clone())
        .await?;
    source.revalidate_retained().await?;
    let row = rows
        .into_iter()
        .find(|row| row.id == id && row.provider_id == provider)
        .ok_or(ClientError::InvalidResponse)?;
    if row.claim_required || !row.revision.is_some_and(|revision| revision >= 0) {
        return Err(ClientError::InvalidResponse);
    }
    Ok(row)
}
fn provider_roster<'a>(
    app: &'a AppState,
    provider: &'a str,
) -> impl Iterator<Item = &'a ProviderAccount> {
    app.auth
        .accounts
        .iter()
        .filter(move |account| account.provider_id == provider)
}

fn replace_roster(
    app: &mut AppState,
    provider: &str,
    captured: &[ProviderAccount],
    accounts: &[ProviderAccountView],
) -> Result<(), ClientError> {
    // A newer local change (including a verified claim) wins over this read.
    if !provider_roster(app, provider).eq(captured) {
        return Err(ClientError::StaleContext);
    }
    let roster = accounts
        .iter()
        .filter(|account| account.provider_id == provider)
        .map(account_row)
        .collect::<Vec<_>>();
    let changed = {
        let readiness = |account: &ProviderAccount| account.status == ProviderAccountStatus::Ready;
        let previous = captured
            .iter()
            .map(|account| (account.id.as_str(), readiness(account)))
            .collect::<BTreeMap<_, _>>();
        let current = roster
            .iter()
            .map(|account| (account.id.as_str(), readiness(account)))
            .collect::<BTreeMap<_, _>>();
        previous != current
    };
    if changed {
        app.auth.selection_epoch = Default::default();
    }
    app.auth
        .accounts
        .retain(|account| account.provider_id != provider);
    app.account_catalogs.retain(|(scope, id), _| {
        scope != provider || roster.iter().any(|account| &account.id == id)
    });
    app.auth.accounts.extend(roster);
    Ok(())
}

pub(crate) fn upsert(app: &mut AppState, account: &ProviderAccountView) {
    let projection = provider_account_from_auth(account.clone());
    // Labels and secret replacements alone don't change what selection uses.
    let readiness_changed = app
        .auth
        .accounts
        .iter()
        .find(|a| a.provider_id == account.provider_id && a.id == account.id)
        .is_none_or(|a| a.status != projection.status || a.usable() != projection.usable());
    if readiness_changed {
        app.auth.selection_epoch = Default::default();
    }
    app.auth
        .accounts
        .retain(|a| a.provider_id != account.provider_id || a.id != account.id);
    app.auth.accounts.push(projection);
}

fn account_row(account: &ProviderAccountView) -> ProviderAccount {
    ProviderAccount {
        detail: kanto_frontend_shared::presentation::provider_accounts::account_detail(account),
        method: account.method.clone(),
        region: account.region.clone(),
        id: account.id.clone(),
        provider_id: account.provider_id.clone(),
        label: account.label.clone(),
        credential_present: account.credential_present,
        status: kanto_frontend_shared::presentation::provider_accounts::account_status(account),
    }
}

#[cfg(all(test, feature = "server"))]
mod tests;
