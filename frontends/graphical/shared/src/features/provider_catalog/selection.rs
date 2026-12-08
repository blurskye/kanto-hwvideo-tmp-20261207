use super::state::ProviderAccountStatus;
use super::state::{PersistedRuntimeSelection, ProviderAccount};
use crate::models::AppState;
use kanto_client::providers::{ProviderAccountsConnection as _, ProviderCatalogConnection as _};
use kanto_contracts::providers::accounts::ProviderAccountView;
use kanto_contracts::providers::catalog::CatalogModelView;
use kanto_contracts::providers::usage::ProviderUsageView;
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct PersistedSelectionResponses {
    pub provider_id: String,
    pub catalog: Option<kanto_contracts::providers::catalog::AccountCatalog>,
    pub setup_status: u16,
    pub accounts_status: u16,
    pub accounts: Vec<ProviderAccountView>,
    pub models_status: u16,
    pub models: Vec<CatalogModelView>,
    pub usage: Option<ProviderUsageView>,
}
pub(crate) fn reduce(
    setup: u16,
    accounts: (u16, Vec<ProviderAccountView>),
    models: (u16, Vec<CatalogModelView>),
    usage: Option<ProviderUsageView>,
) -> PersistedRuntimeSelection {
    if setup == 409 {
        return PersistedRuntimeSelection::SetupRequired;
    }
    if accounts.0 != 200
        || models.0 != 200
        || !accounts
            .1
            .iter()
            .any(kanto_frontend_shared::presentation::runtime_selection::is_ready)
    {
        return PersistedRuntimeSelection::Unauthorized;
    }
    PersistedRuntimeSelection::Ready {
        accounts: accounts.1,
        models: models.1,
        usage,
    }
}
pub(crate) fn apply_responses(app: &mut AppState, mut response: PersistedSelectionResponses) {
    let provider_id = response.provider_id.clone();
    if let Some(catalog) = response
        .catalog
        .clone()
        .filter(|c| c.provider_id == provider_id)
    {
        if app
            .account_catalogs
            .get(&(catalog.provider_id.clone(), catalog.account_id.clone()))
            .is_some_and(|old| old.revision > catalog.revision)
        {
            return;
        }
        if app.catalog_account(&provider_id).as_deref() != Some(catalog.account_id.as_str()) {
            response.models_status = 409;
            response.models.clear();
            response.usage = None;
        }
        publish_catalog(app, catalog);
    } else {
        response.models_status = 409;
        response.models.clear();
        response.usage = None;
    }
    // Automatic choices are chat models; a media-only model stays listed for media settings.
    let first_chat_model = response
        .models
        .iter()
        .find(|model| model.is_conversation())
        .map(|model| model.id.clone());
    if let (200, Some(first_chat_model)) = (response.models_status, first_chat_model) {
        if app.effective_provider() == provider_id {
            let effective_model = app.effective_model();
            // A removed model/variant stays pinned and unavailable. Never turn
            // an explicit Fast selection into Standard (or vice versa).
            if effective_model.trim().is_empty() {
                let fallback = first_chat_model.clone();
                app.runtime.selection_epoch = Default::default();
                app.runtime.selected_model = fallback.clone();
                if app.runtime.model_override.is_some() {
                    app.runtime.model_override = Some(fallback);
                }
            }
            for agent in &mut app.agents.items {
                if agent.provider == provider_id && agent.model.trim().is_empty() {
                    agent.model = first_chat_model.clone();
                }
            }
        }
    }
    if app.effective_provider() != provider_id {
        return;
    }
    app.persisted_selection = reduce(
        response.setup_status,
        (response.accounts_status, response.accounts),
        (response.models_status, response.models),
        response.usage,
    );
}
/// Publish display metadata without changing model/account pins, drafts or usage.
pub(crate) fn publish_catalog(
    app: &mut AppState,
    catalog: kanto_contracts::providers::catalog::AccountCatalog,
) {
    let key = (catalog.provider_id.clone(), catalog.account_id.clone());
    if app
        .account_catalogs
        .get(&key)
        .is_none_or(|old| old.revision < catalog.revision)
    {
        app.account_catalogs.insert(key, catalog);
    }
}

/// While `active`, load the model list of each signed-in account that has none yet.
pub(crate) fn use_ready_catalogs(app: dioxus::prelude::Signal<AppState>, active: bool) {
    use dioxus::prelude::*;
    let ready = use_memo(move || {
        app.read()
            .auth
            .accounts
            .iter()
            .filter(|account| account.status == ProviderAccountStatus::Ready)
            .map(|account| (account.provider_id.clone(), account.id.clone()))
            .collect::<Vec<_>>()
    });
    use_effect(use_reactive!(|active| {
        let mut accounts = ready();
        accounts.retain(|key| !app.peek().account_catalogs.contains_key(key));
        if !active || accounts.is_empty() {
            return;
        }
        let source = crate::features::run_view::capture(app);
        let mut app = app;
        spawn(async move {
            for (provider, account) in accounts {
                let Ok(endpoint) = source.endpoint() else {
                    break;
                };
                let result = endpoint.list_provider_models(provider, account).await;
                if !source.current() {
                    return;
                }
                if let Ok(catalog) = result {
                    app.with_mut(|state| {
                        let ready = state.auth.accounts.iter().any(|account| {
                            account.provider_id == catalog.provider_id
                                && account.id == catalog.account_id
                                && account.status == ProviderAccountStatus::Ready
                        });
                        if ready {
                            publish_catalog(state, catalog);
                        }
                    });
                }
            }
        });
    }));
}

pub(crate) async fn fetch_selection<
    C: kanto_client::providers::ProviderAccountsConnection
        + kanto_client::providers::ProviderCatalogConnection,
>(
    connection: &C,
    provider: &str,
    selected: Option<String>,
) -> Result<PersistedSelectionResponses, kanto_client::connection::ClientError> {
    let accounts = connection
        .list_provider_accounts(provider.to_owned())
        .await?;
    let selected = selected.or_else(|| {
        kanto_frontend_shared::presentation::runtime_selection::ready_account(&accounts)
            .map(|account| account.id.clone())
    });
    let catalog = if let Some(account) = selected {
        Some(
            connection
                .list_provider_models(provider.to_owned(), account)
                .await?,
        )
    } else {
        None
    };
    let models = catalog
        .as_ref()
        .map(|c| c.models.clone())
        .unwrap_or_default();
    let usage = catalog.as_ref().and_then(|c| c.usage.clone());
    Ok(PersistedSelectionResponses {
        provider_id: provider.into(),
        models_status: if catalog.is_some() { 200 } else { 409 },
        catalog,
        setup_status: 200,
        accounts_status: 200,
        accounts,
        models,
        usage,
    })
}
pub(crate) async fn fetch_connected_selection(
    connection: &crate::features::session::Endpoint,
    provider: &str,
) -> Result<PersistedSelectionResponses, kanto_client::connection::ClientError> {
    fetch_selection(connection, provider, None).await
}

#[cfg(test)]
pub(crate) fn should_refresh(last: Option<&str>, current: &str) -> bool {
    last != Some(current)
}
pub(crate) fn denied(provider_id: &str) -> PersistedSelectionResponses {
    PersistedSelectionResponses {
        provider_id: provider_id.to_owned(),
        catalog: None,
        setup_status: 200,
        accounts_status: 403,
        accounts: vec![],
        models_status: 403,
        models: vec![],
        usage: None,
    }
}

/// Persisted/effective runtime selection behavior. Catalog and account
/// projections stay keyed to the ready account the effective provider is
/// using; a late reply for another account/provider never rewrites it.
impl AppState {
    pub(crate) fn catalog_account(&self, provider: &str) -> Option<String> {
        let ready = |a: &&ProviderAccount| a.provider_id == provider && a.usable();
        // A removed or signed-out account must not hide the one that replaced it.
        if self.effective_provider() == provider {
            if let Some(id) = self.auth.active_account_id.as_ref().filter(|id| {
                self.auth
                    .accounts
                    .iter()
                    .filter(ready)
                    .any(|a| &a.id == *id)
            }) {
                return Some(id.clone());
            }
        }
        let mut ready = self.auth.accounts.iter().filter(ready);
        let first = ready.next()?;
        ready.next().is_none().then(|| first.id.clone())
    }
    /// Ready catalog for one provider without building/cloning the whole map.
    /// Use this for single-provider lookups; keep `model_catalogs()` for the
    /// memoized multi-provider projection.
    pub(crate) fn catalog_for(
        &self,
        provider: &str,
    ) -> Option<&[kanto_contracts::providers::catalog::CatalogModelView]> {
        let account = self.catalog_account(provider)?;
        self.account_catalogs
            .get(&(provider.to_owned(), account))
            .map(|catalog| catalog.models.as_slice())
    }
    /// Derived display projection, never a provider-wide entitlement/cache.
    pub(crate) fn model_catalogs(
        &self,
    ) -> std::collections::BTreeMap<
        String,
        Vec<kanto_contracts::providers::catalog::CatalogModelView>,
    > {
        self.account_catalogs
            .values()
            .filter(|c| {
                self.catalog_account(&c.provider_id).as_deref() == Some(c.account_id.as_str())
            })
            .map(|c| {
                let chat_models = c
                    .models
                    .iter()
                    .filter(|model| model.is_conversation())
                    .cloned()
                    .collect::<Vec<_>>();
                (c.provider_id.clone(), chat_models)
            })
            .collect()
    }

    pub(crate) fn effective_provider(&self) -> String {
        self.runtime.provider.clone()
    }

    pub(crate) fn effective_model(&self) -> String {
        self.runtime
            .model_override
            .clone()
            .unwrap_or_else(|| self.runtime.selected_model.clone())
    }

    pub(crate) fn effective_thinking(&self) -> kanto_contracts::providers::ThinkingVariant {
        self.runtime
            .thinking_override
            .unwrap_or(self.runtime.selected_thinking_variant)
    }

    pub(crate) fn effective_speed(&self) -> kanto_contracts::providers::SpeedVariant {
        self.runtime.speed_override.unwrap_or_default()
    }

    pub(crate) fn current_runtime_selection(
        &self,
    ) -> kanto_contracts::conversations::sessions::DefaultRuntimeSelection {
        kanto_contracts::conversations::sessions::DefaultRuntimeSelection {
            model_selection: self.runtime.model_selection.clone(),
            agent_id: self.runtime.selected_agent_id.clone(),
            provider_id: self.effective_provider(),
            model_id: self.effective_model(),
            thinking_variant: self.effective_thinking(),
        }
    }

    pub(crate) fn apply_runtime_selection(
        &mut self,
        selection: &kanto_contracts::conversations::sessions::DefaultRuntimeSelection,
    ) {
        self.runtime.selection_epoch = Default::default();
        let provider_changed = self.runtime.provider != selection.provider_id;
        self.runtime.selected_agent_id = selection.agent_id.clone();
        self.runtime.model_selection = selection.model_selection.clone();
        self.runtime.pool_label = selection.model_selection.as_ref().and_then(|selection| {
            matches!(
                selection,
                kanto_contracts::providers::pools::ModelSelection::PoolAlias { .. }
            )
            .then(|| "Saved pool alias".into())
        });
        self.runtime.provider = selection.provider_id.clone();
        self.runtime.selected_model = selection.model_id.clone();
        self.runtime.model_override = Some(selection.model_id.clone());
        // A saved selection has no speed tier, so a Fast choice from another chat or model must not carry over.
        self.runtime.speed_override = None;
        let thinking = selection.thinking_variant;
        self.runtime.selected_thinking_variant = thinking;
        self.runtime.thinking_override = Some(thinking);
        self.auth
            .select_provider(&selection.provider_id, provider_changed);
    }

    pub(crate) fn remember_empty_runtime(&mut self) {
        self.default_runtime_edit = Default::default();
        self.empty_runtime = Some(self.current_runtime_selection());
    }

    pub(crate) fn restore_empty_runtime(&mut self) {
        if let Some(selection) = self.empty_runtime.clone() {
            self.apply_runtime_selection(&selection);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::providers::ThinkingVariant;

    #[test]
    fn refreshes_only_changed_provider() {
        assert!(should_refresh(None, "a"));
        assert!(should_refresh(Some("a"), "b"));
        assert!(!should_refresh(Some("a"), "a"));
    }
    #[test]
    fn maps_guarded_states() {
        assert!(matches!(
            reduce(409, (200, vec![]), (200, vec![]), None),
            PersistedRuntimeSelection::SetupRequired
        ));
        assert!(matches!(
            reduce(200, (403, vec![]), (403, vec![]), None),
            PersistedRuntimeSelection::Unauthorized
        ));
    }

    #[test]
    fn unscoped_catalog_cannot_replace_active_runtime_state() {
        let mut app = AppState::default();
        app.runtime.provider = "opencode-free".into();
        apply_responses(
            &mut app,
            PersistedSelectionResponses {
                provider_id: "opencode-go".into(),
                catalog: None,
                setup_status: 200,
                accounts_status: 200,
                accounts: vec![],
                models_status: 200,
                models: vec![CatalogModelView {
                    family: None,
                    id: "go-model".into(),
                    label: "Go Model".into(),
                    selection_notice: None,
                    protocol: kanto_contracts::providers::catalog::ModelProtocol::OpenAiCompatible,
                    speed_variants: vec![],
                    supports_forced_tool_choice: false,
                    operations: vec![
                        kanto_contracts::providers::operations::ProviderOperation::Conversation,
                    ],
                    capabilities: Default::default(),
                    cached_at: 1,
                }],
                usage: None,
            },
        );
        assert!(matches!(
            app.persisted_selection,
            PersistedRuntimeSelection::Loading
        ));
        assert!(app.account_catalogs.is_empty());
    }

    #[test]
    fn removed_fast_selection_is_not_replaced_by_standard() {
        let mut app = AppState::default();
        app.runtime.provider = "openai".into();
        app.runtime.selected_model = "fixture-fast".into();
        app.runtime.model_override = Some("fixture-fast".into());
        apply_responses(
            &mut app,
            PersistedSelectionResponses {
                provider_id: "openai".into(),
                catalog: None,
                setup_status: 200,
                accounts_status: 200,
                accounts: vec![],
                models_status: 200,
                models: vec![CatalogModelView {
                    family: None,
                    id: "fixture".into(),
                    label: "Fixture".into(),
                    selection_notice: None,
                    protocol: kanto_contracts::providers::catalog::ModelProtocol::OpenAiResponses,
                    speed_variants: vec![],
                    supports_forced_tool_choice: false,
                    operations: vec![
                        kanto_contracts::providers::operations::ProviderOperation::Conversation,
                    ],
                    capabilities: Default::default(),
                    cached_at: 2,
                }],
                usage: None,
            },
        );
        assert_eq!(app.effective_model(), "fixture-fast");
        assert_eq!(app.runtime.selected_model, "fixture-fast");
        assert!(app.account_catalogs.is_empty());
    }

    #[test]
    fn preserves_separate_usage_payload_when_runtime_is_ready() {
        let usage = ProviderUsageView {
            provider_id: "p".into(),
            account_id: "a".into(),
            usage: kanto_contracts::providers::usage::ProviderUsage {
                subscription_quota: kanto_contracts::providers::quota::Status::Unavailable,
                payg: kanto_contracts::providers::payg::Status::Unavailable,
            },
            cached_at: 1,
        };
        let state = reduce(
            200,
            (
                200,
                vec![ProviderAccountView {
                    region: String::new(),
                    connection_message: None,
                    method: String::new(),
                    revision: None,
                    operation_id: None,
                    claim_required: false,
                    id: "a".into(),
                    provider_id: "p".into(),
                    label: "Account".into(),
                    enabled: true,
                    credential_present: true,
                    signed_in_as: None,
                    plan: None,
                }],
            ),
            (
                200,
                vec![CatalogModelView {
                    family: None,
                    id: "m".into(),
                    label: "Model".into(),
                    selection_notice: None,
                    protocol: kanto_contracts::providers::catalog::ModelProtocol::OpenAiCompatible,
                    speed_variants: vec![],
                    supports_forced_tool_choice: false,
                    operations: vec![
                        kanto_contracts::providers::operations::ProviderOperation::Conversation,
                    ],
                    capabilities: Default::default(),
                    cached_at: 1,
                }],
            ),
            Some(usage.clone()),
        );
        assert!(matches!(
            state,
            PersistedRuntimeSelection::Ready { usage: Some(found), .. } if found == usage
        ));
    }

    #[test]
    fn empty_chat_runtime_is_restored_after_viewing_another_chat() {
        let mut state = AppState::default();
        state.runtime.provider = "empty-provider".into();
        state.runtime.selected_model = "empty-model".into();
        state.runtime.model_override = Some("empty-model".into());
        state.chat.input = "kept across chat navigation".into();
        state.chat.attachment_uploads = 2;
        state.remember_empty_runtime();

        state.apply_runtime_selection(
            &kanto_contracts::conversations::sessions::DefaultRuntimeSelection {
                model_selection: None,
                agent_id: "coding".into(),
                provider_id: "chat-provider".into(),
                model_id: "chat-model".into(),
                thinking_variant: ThinkingVariant::Default,
            },
        );
        assert_eq!(state.effective_model(), "chat-model");
        assert_eq!(state.chat.input, "kept across chat navigation");
        assert_eq!(state.chat.attachment_uploads, 2);

        state.restore_empty_runtime();
        assert_eq!(state.effective_provider(), "empty-provider");
        assert_eq!(state.effective_model(), "empty-model");
        assert_eq!(state.chat.input, "kept across chat navigation");
        assert_eq!(state.chat.attachment_uploads, 2);
    }

    #[test]
    fn current_runtime_selection_captures_effective_model_override() {
        let mut state = AppState::default();
        state.runtime.provider = "provider".into();
        state.runtime.selected_model = "agent-model".into();
        state.runtime.model_override = Some("picked-model".into());

        let selection = state.current_runtime_selection();
        assert_eq!(selection.provider_id, "provider");
        assert_eq!(selection.model_id, "picked-model");
    }

    #[test]
    fn late_reply_for_previous_runtime_keeps_new_selection_and_draft_uploads() {
        let mut app = AppState::default();
        for account in ["a-account", "b-account"] {
            app.auth
                .accounts
                .push(crate::features::provider_catalog::state::ProviderAccount {
                    id: account.into(),
                    provider_id: account.split('-').next().unwrap().into(),
                    label: account.into(),
                    credential_present: true,
                    status: ProviderAccountStatus::Ready,
                    detail: None,
                    method: String::new(),
                    region: String::new(),
                });
        }
        app.chat.input = "unsent draft".into();
        app.chat.attachment_uploads = 1;
        app.chat
            .attachments
            .push(kanto_contracts::attachments::StoredAttachment {
                id: "upload-1".into(),
                name: "notes.txt".into(),
                content_type: "text/plain".into(),
                size: 12,
            });

        app.apply_runtime_selection(
            &kanto_contracts::conversations::sessions::DefaultRuntimeSelection {
                model_selection: None,
                agent_id: "coding".into(),
                provider_id: "b".into(),
                model_id: "b-model".into(),
                thinking_variant: ThinkingVariant::Default,
            },
        );
        assert_eq!(app.effective_provider(), "b");
        assert_eq!(app.auth.active_account_id.as_deref(), Some("b-account"));

        // A slow reply for provider A arrives after the switch.
        apply_responses(
            &mut app,
            PersistedSelectionResponses {
                provider_id: "a".into(),
                catalog: Some(kanto_contracts::providers::catalog::AccountCatalog {
                    provider_id: "a".into(),
                    account_id: "a-account".into(),
                    revision: 1,
                    models: vec![],
                    usage: None,
                }),
                setup_status: 200,
                accounts_status: 200,
                accounts: vec![],
                models_status: 200,
                models: vec![CatalogModelView {
                    family: None,
                    id: "late-a-model".into(),
                    label: "Late".into(),
                    selection_notice: None,
                    protocol: kanto_contracts::providers::catalog::ModelProtocol::OpenAiCompatible,
                    speed_variants: vec![],
                    supports_forced_tool_choice: false,
                    operations: vec![
                        kanto_contracts::providers::operations::ProviderOperation::Conversation,
                    ],
                    capabilities: Default::default(),
                    cached_at: 2,
                }],
                usage: None,
            },
        );
        assert_eq!(app.effective_provider(), "b");
        assert_eq!(app.effective_model(), "b-model");
        assert_eq!(app.auth.active_account_id.as_deref(), Some("b-account"));
        assert_eq!(app.chat.input, "unsent draft");
        assert_eq!(app.chat.attachment_uploads, 1);
        assert_eq!(app.chat.attachments.len(), 1);

        // Navigating back to A still shows the retained draft, not the late reply.
        app.apply_runtime_selection(
            &kanto_contracts::conversations::sessions::DefaultRuntimeSelection {
                model_selection: None,
                agent_id: "coding".into(),
                provider_id: "a".into(),
                model_id: "a-model".into(),
                thinking_variant: ThinkingVariant::Default,
            },
        );
        assert_eq!(app.effective_provider(), "a");
        assert_eq!(app.chat.input, "unsent draft");
        assert_eq!(app.chat.attachment_uploads, 1);
    }
}
