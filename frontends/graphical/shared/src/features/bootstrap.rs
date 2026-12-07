//! Application bootstrap: first-run state and connected session loading.
pub(crate) mod notice;
use crate::features::agents::state::agent_from_store;
use crate::features::conversations::state::sidebar_chat_from_store;
use crate::features::projects::state::sidebar_project_from_store;
use crate::features::provider_catalog::selection::fetch_connected_selection;
use crate::features::provider_catalog::state::{provider_account_from_auth, ProviderAccountStatus};
use crate::models::AppState;
use kanto_client::conversations::ConversationConnection;
#[cfg(test)]
use kanto_contracts::configuration::StoredAgent;
use kanto_contracts::conversations::sessions::{StoredChatSummary, StoredProject};
use kanto_contracts::providers::accounts::ProviderAccountView;
use serde::{Deserialize, Serialize};

/// Per-machine bootstrap cache scope. Cached payloads are local view state
/// only; the fresh bootstrap always replaces them.
#[cfg(test)]
pub(crate) fn cache_scope(runtime_id: &str) -> String {
    format!("bootstrap::{runtime_id}")
}

#[cfg(test)]
pub(crate) fn cached_bootstrap(raw: &str) -> Option<DisplayCache> {
    serde_json::from_str(raw).ok()
}

#[cfg(test)]
pub(crate) fn encode_bootstrap(bootstrap: &DisplayCache) -> Option<String> {
    serde_json::to_string(bootstrap).ok()
}

#[cfg(target_arch = "wasm32")]
pub(crate) async fn load_app_bootstrap(
    expected_binding: Option<kanto_contracts::identity::SessionBinding>,
    authority: crate::features::authority_retirement::Epoch,
) -> (AppBootstrap, Option<String>) {
    let result = async {
        let binding = expected_binding
            .clone()
            .ok_or(kanto_client::connection::ClientError::Unauthorized)?;
        let connection =
            kanto_client::browser::BrowserConnection::same_origin()?.for_session(binding)?;
        quiet_startup_read(
            || load_connected_bootstrap(&connection),
            || authority.current(),
        )
        .await
    }
    .await;
    match result {
        Ok(bootstrap) => (bootstrap, None),
        Err(_) => (
            AppBootstrap {
                principal_id: expected_binding.as_ref().map(|b| b.principal_id.clone()),
                binding: expected_binding,
                ..Default::default()
            },
            None,
        ),
    }
}

/// Server rendering uses only the composition-injected authenticated
/// connection. There is no generated-API fallback in this build.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn load_server_bootstrap(
    endpoint: Result<crate::features::session::Endpoint, kanto_client::connection::ClientError>,
    expected_binding: Option<kanto_contracts::identity::SessionBinding>,
    authority: crate::features::authority_retirement::Epoch,
) -> (AppBootstrap, Option<String>) {
    let result = match endpoint {
        Ok(endpoint) => {
            quiet_startup_read(
                || load_connected_bootstrap(&endpoint),
                || authority.current(),
            )
            .await
        }
        Err(error) => Err(error),
    };
    match result {
        Ok(bootstrap) => {
            if expected_binding.is_some() && bootstrap.binding != expected_binding {
                return (
                    AppBootstrap::default(),
                    Some("The signed-in account changed. Reload before continuing.".into()),
                );
            }
            (bootstrap, None)
        }
        Err(_) => (
            AppBootstrap {
                principal_id: expected_binding.as_ref().map(|b| b.principal_id.clone()),
                binding: expected_binding,
                ..Default::default()
            },
            None,
        ),
    }
}
// Retry only this captured read. Exhaustion waits for the next ordinary read;
// it never creates a polling owner or writes a failure into the shell.
async fn quiet_startup_read<
    T,
    F: std::future::Future<Output = Result<T, kanto_client::connection::ClientError>>,
>(
    mut read: impl FnMut() -> F,
    current: impl Fn() -> bool,
) -> Result<T, kanto_client::connection::ClientError> {
    use kanto_client::connection::ClientError;
    let mut delays = [250, 500, 1000].into_iter();
    while current() {
        let result = read().await;
        if !current() {
            break;
        }
        if !matches!(&result, Err(error) if !error.definitely_rejected()) {
            return result;
        }
        let Some(delay) = delays.next() else {
            return result;
        };
        futures_timer::Delay::new(std::time::Duration::from_millis(delay)).await;
    }
    Err(ClientError::StaleContext)
}

pub(crate) fn bootstrap_provider(bootstrap: &AppBootstrap) -> String {
    if let Some(selection) = bootstrap
        .configuration
        .as_ref()
        .and_then(|c| c.default_runtime.as_ref())
    {
        return selection.provider_id.clone();
    }
    kanto_frontend_shared::presentation::runtime_selection::starting_provider(&bootstrap.accounts)
}
pub(crate) async fn load_connected_bootstrap(
    connection: &crate::features::session::Endpoint,
) -> Result<AppBootstrap, kanto_client::connection::ClientError> {
    use kanto_client::configuration::ConfigurationConnection;
    use kanto_client::{identity::IdentityConnection as _, projects::ProjectConnection as _};
    let status = connection.auth_status().await?;
    let (configuration, directories, selected_project, projects) = futures_util::try_join!(
        connection.load_configuration(),
        connection.projects(),
        connection.selected_project(),
        connection.list_projects(),
    )?;
    let mut bootstrap = AppBootstrap {
        principal_id: status.principal_id,
        username: status.username,
        binding: status.binding,
        directories,
        selected_project,
        chats: Vec::new(),
        projects,
        configuration: Some(configuration),
        ..Default::default()
    };
    use futures_util::{StreamExt, TryStreamExt};
    use kanto_client::providers::ProviderAccountsConnection as _;
    let accounts: Vec<Vec<ProviderAccountView>> =
        futures_util::stream::iter(kanto_contracts::providers::inventory::all_providers())
            .map(|provider| connection.list_provider_accounts(provider.id.into()))
            .buffered(4)
            .try_collect()
            .await?;
    bootstrap.accounts = accounts.into_iter().flatten().collect();
    let selected = bootstrap_provider(&bootstrap);
    let mut providers = bootstrap
        .accounts
        .iter()
        .filter(|a| kanto_frontend_shared::presentation::runtime_selection::is_ready(a))
        .map(|a| a.provider_id.clone())
        .collect::<std::collections::BTreeSet<_>>();
    providers.insert(selected.clone());
    for provider in providers {
        // One provider's catalog can fail without failing the whole bootstrap.
        // That provider's models stay unlisted; no other account or model is chosen.
        let Ok(response) = fetch_connected_selection(connection, &provider).await else {
            continue;
        };
        if provider == selected {
            bootstrap.selection = Some(response);
        } else {
            bootstrap.catalogs.push(response);
        }
    }
    Ok(bootstrap)
}

#[cfg(test)]
#[derive(Serialize, Deserialize)]
pub(crate) struct DisplayCache {
    principal_id: Option<String>,
    username: Option<String>,
    machine_name: String,
    directories: Vec<kanto_contracts::projects::ProjectDirectory>,
    projects: Vec<StoredProject>,
}

#[cfg(test)]
impl From<AppBootstrap> for DisplayCache {
    fn from(bootstrap: AppBootstrap) -> Self {
        Self {
            principal_id: bootstrap.principal_id,
            username: bootstrap.username,
            machine_name: bootstrap
                .configuration
                .and_then(|c| c.machine_name)
                .unwrap_or_default(),
            directories: bootstrap.directories,
            projects: bootstrap.projects,
        }
    }
}

/// Saved metadata is display-only, under this already verified original owner.
/// Do not restore cached policy, model/account selections, memory, text or grants.
#[cfg(test)]
pub(crate) fn display_cache(
    initial: &AppState,
    cached: DisplayCache,
    principal: &str,
) -> Option<AppState> {
    if cached.principal_id.as_deref() != Some(principal) {
        return None;
    }
    let mut state = initial.clone();
    if state.configuration.is_none()
        && state.machine_name.is_empty()
        && !state.configuration_pending
        && !state.configuration_edit.composing
        && !crate::features::configuration::operations::blocks_retirement(&state)
    {
        state.machine_name = cached.machine_name;
    }
    state.auth.username = cached.username;
    state.projects.registered = cached.directories;
    state.projects.items = cached
        .projects
        .into_iter()
        .filter_map(sidebar_project_from_store)
        .collect();
    Some(state)
}

#[cfg(test)]
pub(crate) struct Refresh {
    fresh: AppState,
    configuration: bool,
    project: bool,
    runtime: bool,
    pub(crate) initialized_runtime: bool,
    pub(crate) selection_changed: bool,
    pub(crate) authority_changed: bool,
}

#[cfg(test)]
pub(crate) fn prepare_refresh(
    state: &AppState,
    initial: &AppState,
    bootstrap: AppBootstrap,
) -> Option<Refresh> {
    if state.auth.principal_id.is_some() && state.auth.principal_id != bootstrap.principal_id {
        return None;
    }
    let mut fresh = bootstrap.into_app_state();
    let refresh_configuration = state.configuration_edit == initial.configuration_edit
        && !state.configuration_pending
        && !state.configuration_edit.composing
        && !crate::features::configuration::operations::blocks_retirement(state)
        && !crate::features::configuration::draft_changed(state)
        && state.configuration.as_ref().is_none_or(|known| {
            fresh
                .configuration
                .as_ref()
                .is_some_and(|saved| saved.revision >= known.revision)
        });
    let runtime_untouched = state.runtime.selection_epoch == initial.runtime.selection_epoch
        && state.auth.selection_epoch == initial.auth.selection_epoch
        && state.default_runtime_edit == initial.default_runtime_edit;
    // The verified root mounts before metadata, so a typed draft can be
    // in the composer before the first saved model. Text/uploads are not a model choice.
    // An absent New-chat selection is the existing initialization marker; once
    // populated, later refreshes retain the ordinary draft/selection guards.
    let initialize_runtime = runtime_untouched
        && refresh_configuration
        && fresh.configuration.is_some()
        && initial.configuration.is_none()
        && state.configuration.is_none()
        && initial.empty_runtime.is_none()
        && state.empty_runtime.is_none()
        && initial.runtime.selected_model.is_empty()
        && initial.runtime.model_override.is_none()
        && initial.runtime.model_selection.is_none()
        && state.runtime.selected_model.is_empty()
        && state.runtime.model_override.is_none()
        && state.runtime.model_selection.is_none()
        && initial.chat.selected_chat == 0
        && state.chat.selected_chat == 0
        && state.projects.selected_id == initial.projects.selected_id
        && state.ui.project_selection_view == initial.ui.project_selection_view
        && state.projects.pending.is_none()
        && !state.chat.conversation_pending
        && state.chat.goal_pending.is_none()
        && state.chat.pending_submission.is_none()
        && state.chat.pending_run_chat_id.is_none()
        && state.chat.run_activity.is_none()
        && !crate::features::chat_sessions::pending_send::has_pending(state);
    let refresh_project = state.chat.draft_activity == initial.chat.draft_activity
        && state.chat.selected_chat == initial.chat.selected_chat
        && state.projects.selected_id == initial.projects.selected_id
        && state.projects.pending.is_none()
        && state.chat.attachments.is_empty()
        && state.chat.attachment_uploads == 0;
    // A fresh paired refresh may keep only this mount's already verified
    // opaque proof. A DTO/cache can never create one; cookie replacement clears
    // it. The composition owner verifies the exact endpoint before this merge.
    fresh.auth.paired_owner = state.auth.paired_owner.clone().filter(|owner| {
        let identity: crate::features::session::OwnerIdentity = owner.clone().into();
        fresh.auth.binding.is_none()
            && identity.is_valid()
            && fresh.auth.principal_id.as_deref() == Some(identity.principal_id.as_str())
    });
    let refresh_runtime =
        runtime_untouched && refresh_configuration && (refresh_project || initialize_runtime);
    let mut account_epoch = state.auth.selection_epoch.clone();
    let new_account = fresh.auth.active_account_id.take();
    fresh.auth.active_account_id = state.auth.active_account_id.clone();
    if fresh.auth.active_account_id.as_ref().is_some_and(|id| {
        !fresh
            .auth
            .accounts
            .iter()
            .any(|account| &account.id == id && account.status == ProviderAccountStatus::Ready)
    }) {
        let epoch = fresh.auth.selection_epoch.clone();
        fresh.auth.select_provider(&state.runtime.provider, true);
        account_epoch = std::mem::replace(&mut fresh.auth.selection_epoch, epoch);
    }
    if refresh_runtime {
        fresh.auth.active_account_id = new_account;
    }
    if !initialize_runtime {
        fresh.auth.selection_epoch = account_epoch;
    }

    let authority_changed = fresh.auth.owner_identity() != state.auth.owner_identity()
        || fresh.auth.principal_id != state.auth.principal_id;
    let selection_changed = (refresh_runtime && {
        let mut comparable = fresh.runtime.clone();
        comparable.selection_epoch = state.runtime.selection_epoch.clone();
        comparable.picker = state.runtime.picker;
        comparable != state.runtime
    }) || fresh.auth.active_account_id != state.auth.active_account_id;

    Some(Refresh {
        fresh,
        configuration: refresh_configuration,
        project: refresh_project,
        runtime: refresh_runtime,
        initialized_runtime: initialize_runtime,
        selection_changed,
        authority_changed,
    })
}

#[cfg(test)]
impl Refresh {
    pub(crate) fn apply(self, state: &mut AppState, retired: bool) {
        let fresh = self.fresh;
        state.auth.username = fresh.auth.username;
        state.auth.principal_id = fresh.auth.principal_id;
        state.auth.binding = fresh.auth.binding;
        state.auth.paired_owner = fresh.auth.paired_owner;
        state.auth.accounts = fresh.auth.accounts;
        state.auth.active_account_id = fresh.auth.active_account_id;
        // Retirement already invalidated the live epoch; never restore the old one.
        if !retired {
            state.auth.selection_epoch = fresh.auth.selection_epoch;
        }
        state.account_catalogs = fresh.account_catalogs;
        state.persisted_selection = fresh.persisted_selection;
        if self.configuration {
            state.machine_name = fresh.machine_name;
            state.configuration = fresh.configuration;
            state.agents = fresh.agents;
            state.preferences = fresh.preferences;
        }
        state.projects.registered = fresh.projects.registered;
        state.projects.items = fresh.projects.items;
        if self.project {
            state.projects.selected_id = fresh.projects.selected_id;
            state.chat.pinned_project_id = crate::features::projects::selected_record(state);
        }
        if self.runtime && self.selection_changed {
            let picker = state.runtime.picker;
            state.runtime = fresh.runtime;
            state.runtime.picker = picker;
        }
        if self.runtime && (self.selection_changed || self.initialized_runtime) {
            state.empty_runtime = fresh.empty_runtime;
        }
    }
}

#[cfg(test)]
pub(crate) fn changed_principal(state: &mut AppState) {
    state.ui.project_load_error =
        Some("This machine's identity changed. Reopen it; your draft was kept.".into());
}

impl AppBootstrap {
    pub(crate) fn into_app_state(self) -> AppState {
        let mut state = AppState::default();
        state.machine_name = self
            .configuration
            .as_ref()
            .and_then(|c| c.machine_name.clone())
            .unwrap_or_default();
        state.auth.principal_id = self.principal_id;
        state.auth.username = self.username;
        state.auth.binding = self.binding;
        state.projects.registered = self.directories;
        state.projects.selected_id = self.selected_project;
        state.chat.pinned_project_id = crate::features::projects::selected_record(&state);
        state.projects.chats = self
            .chats
            .into_iter()
            .map(sidebar_chat_from_store)
            .collect();
        state.projects.items = self
            .projects
            .into_iter()
            .filter_map(sidebar_project_from_store)
            .collect();
        state.agents.items = self
            .configuration
            .as_ref()
            .map(|c| c.agents.iter().cloned().map(agent_from_store).collect())
            .unwrap_or_default();
        state.auth.accounts = self
            .accounts
            .into_iter()
            .map(provider_account_from_auth)
            .collect();
        state.preferences = self
            .configuration
            .as_ref()
            .map(|c| c.preferences.clone())
            .unwrap_or_default();
        state.chat.composer_motion = state.preferences.composer_motion;
        state.chat.composer_stick_to_bottom = state.preferences.composer_stick_to_bottom;

        if let Some(default_runtime) = self
            .configuration
            .as_ref()
            .and_then(|c| c.default_runtime.as_ref())
        {
            // An unavailable explicit selection remains selected, never replaced
            // merely because its provider cannot currently authenticate.
            state.apply_runtime_selection(default_runtime);
        }

        state.configuration = self.configuration;
        for catalog in self.catalogs {
            crate::features::provider_catalog::selection::apply_responses(&mut state, catalog);
        }
        if let Some(selection) = self.selection {
            state.runtime.provider = selection.provider_id.clone();
            state.auth.select_provider(&selection.provider_id, false);
            crate::features::provider_catalog::selection::apply_responses(&mut state, selection);
        }
        state.remember_empty_runtime();
        state
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct AppBootstrap {
    pub(crate) configuration: Option<kanto_contracts::configuration::Configuration>,
    pub(crate) principal_id: Option<String>,
    #[serde(default)]
    pub(crate) username: Option<String>,
    pub(crate) binding: Option<kanto_contracts::identity::SessionBinding>,
    pub(crate) directories: Vec<kanto_contracts::projects::ProjectDirectory>,
    pub(crate) selected_project: Option<String>,
    pub(crate) accounts: Vec<ProviderAccountView>,
    pub(crate) chats: Vec<StoredChatSummary>,
    pub(crate) projects: Vec<StoredProject>,
    pub(crate) catalogs:
        Vec<crate::features::provider_catalog::selection::PersistedSelectionResponses>,
    pub(crate) selection:
        Option<crate::features::provider_catalog::selection::PersistedSelectionResponses>,
}

#[cfg(test)]
pub(crate) fn saved_model_bootstrap_fixture() -> AppBootstrap {
    use kanto_contracts::providers::{
        catalog::{AccountCatalog, CatalogModelView, ModelProtocol},
        operations::ProviderOperation,
        ThinkingVariant,
    };
    let selection = kanto_contracts::conversations::sessions::DefaultRuntimeSelection {
        model_selection: None,
        agent_id: "coding".into(),
        provider_id: "custom".into(),
        model_id: "kqa-echo-model".into(),
        thinking_variant: ThinkingVariant::Default,
    };
    let account = ProviderAccountView {
        region: String::new(),
        connection_message: None,
        method: String::new(),
        revision: Some(2),
        operation_id: None,
        claim_required: false,
        id: "kqa-loopback".into(),
        provider_id: "custom".into(),
        label: "KQA loopback echo fixture".into(),
        enabled: true,
        credential_present: true,
        signed_in_as: None,
        plan: None,
    };
    let model = CatalogModelView {
        family: None,
        id: "kqa-echo-model".into(),
        label: "KQA echo fixture".into(),
        protocol: ModelProtocol::OpenAiCompatible,
        speed_variants: vec![],
        supports_forced_tool_choice: false,
        operations: vec![ProviderOperation::Conversation],
        capabilities: Default::default(),
        selection_notice: None,
        cached_at: 2,
    };
    let agent = StoredAgent {
        id: "coding".into(),
        name: "Sisyphus".into(),
        is_main_agent: true,
        is_subagent: true,
        description: String::new(),
        icon: String::new(),
        provider: "opencode-zen".into(),
        model: String::new(),
        default_thinking_variant: "Default".into(),
        prompt: String::new(),
        tools: None,
        tail: None,
        model_selection: None,
    };
    AppBootstrap {
        principal_id: Some("owner".into()),
        configuration: Some(kanto_contracts::configuration::Configuration {
            revision: 2,
            default_runtime: Some(selection),
            agents: vec![agent],
            ..Default::default()
        }),
        accounts: vec![account.clone()],
        selection: Some(
            crate::features::provider_catalog::selection::PersistedSelectionResponses {
                provider_id: "custom".into(),
                catalog: Some(AccountCatalog {
                    provider_id: "custom".into(),
                    account_id: "kqa-loopback".into(),
                    revision: 2,
                    models: vec![model.clone()],
                    usage: None,
                }),
                setup_status: 200,
                accounts_status: 200,
                accounts: vec![account],
                models_status: 200,
                models: vec![model],
                usage: None,
            },
        ),
        ..Default::default()
    }
}

#[cfg(test)]
mod cache_tests {
    use super::{cache_scope, cached_bootstrap, encode_bootstrap, AppBootstrap};
    use crate::models::AppState;

    fn refresh(state: &mut AppState, initial: &AppState, bootstrap: AppBootstrap) -> bool {
        if let Some(refresh) = super::prepare_refresh(state, initial, bootstrap) {
            let initialized = refresh.initialized_runtime;
            refresh.apply(state, false);
            initialized
        } else {
            super::changed_principal(state);
            false
        }
    }

    #[tokio::test]
    async fn quiet_startup_read_recovers_with_cached_projects_and_drafts_intact() {
        let mut bootstrap = super::saved_model_bootstrap_fixture();
        bootstrap
            .projects
            .push(kanto_contracts::conversations::sessions::StoredProject {
                made_by: None,
                id: 1,
                title: "Saved project".into(),
                location: None,
            });
        let initial = bootstrap.clone().into_app_state();
        let mut state = initial.clone();
        state.chat.input = "keep my draft".into();
        state.chat.draft_activity.edited();
        let projects = state.projects.items.clone();
        let attempts = std::cell::Cell::new(0);
        let fresh = super::quiet_startup_read(
            || {
                attempts.set(attempts.get() + 1);
                assert!(state.projects.items == projects);
                assert_eq!(state.chat.input, "keep my draft");
                std::future::ready(if attempts.get() == 1 {
                    Err(kanto_client::connection::ClientError::Offline)
                } else {
                    Ok(bootstrap.clone())
                })
            },
            || true,
        )
        .await
        .unwrap();
        refresh(&mut state, &initial, fresh);
        assert_eq!(attempts.get(), 2);
        assert!(state.projects.items == projects);
        assert_eq!(state.chat.input, "keep my draft");
    }

    #[test]
    fn startup_refresh_keeps_newer_drafts_navigation_uploads_and_runtime_pins() {
        let initial = crate::models::AppState::default();
        let mut state = initial.clone();
        state.chat.input = "typed while connecting".into();
        state.chat.draft_activity.edited();
        state.chat.attachment_uploads = 1;
        state.chat.selected_chat = 42;
        state.projects.selected_id = Some("newer-project".into());
        state
            .runtime
            .set_model_override("opencode-zen", "explicit-model".into());
        state.ui.sidebar_open = true;
        state.ui.active_modal = Some(crate::models::ModalView::Settings);
        let chat = state.chat.clone();
        let runtime = state.runtime.clone();
        let ui = state.ui.clone();
        refresh(&mut state, &initial, AppBootstrap::default());
        assert!(state.chat == chat);
        assert!(state.runtime == runtime);
        assert!(state.ui == ui);
        assert_eq!(state.projects.selected_id.as_deref(), Some("newer-project"));
    }

    #[test]
    fn first_saved_runtime_initializes_after_text_or_attachment_recovery_once() {
        for uploading in [false, true] {
            let mut initial = crate::models::AppState::default();
            initial.auth.principal_id = Some("owner".into());
            let mut state = initial.clone();
            state.chat.input = "未送信 👩‍💻 e\u{301}\r\n  draft  \n".into();
            state.chat.draft_activity.edited();
            // Initialization must not clear or fabricate readiness of a failed journal.
            state.chat.submission_notice = Some("Protected device record operation failed".into());
            if uploading {
                state.chat.attachment_uploads = 1;
                state
                    .chat
                    .attachments
                    .push(kanto_contracts::attachments::StoredAttachment {
                        id: "owned-file".into(),
                        name: "notes.txt".into(),
                        content_type: "text/plain".into(),
                        size: 12,
                    });
            }
            let chat = state.chat.clone();
            let project_epoch = state.ui.project_selection_view.clone();
            let placeholder_epoch = state.runtime.selection_epoch.clone();
            refresh(&mut state, &initial, super::saved_model_bootstrap_fixture());
            assert!(state.chat == chat);
            assert_eq!(state.ui.project_selection_view, project_epoch);
            assert_eq!(state.projects.selected_id, initial.projects.selected_id);
            assert_eq!(state.effective_provider(), "custom");
            assert_eq!(state.effective_model(), "kqa-echo-model");
            assert_eq!(
                state.auth.active_account_id.as_deref(),
                Some("kqa-loopback")
            );
            assert!(state
                .catalog_for("custom")
                .unwrap()
                .iter()
                .any(|model| model.id == state.effective_model()));
            assert_eq!(state.agents.items[0].provider, "opencode-zen");
            assert!(state.agents.items[0].model.is_empty());
            assert_ne!(state.runtime.selection_epoch, placeholder_epoch);
            let runtime = state.runtime.clone();
            let account_epoch = state.auth.selection_epoch.clone();
            let mut later = super::saved_model_bootstrap_fixture();
            later
                .configuration
                .as_mut()
                .unwrap()
                .default_runtime
                .as_mut()
                .unwrap()
                .model_id = "different-saved-default".into();
            refresh(&mut state, &initial, later);
            assert!(state.runtime == runtime);
            assert_eq!(state.auth.selection_epoch, account_epoch);
            assert!(state.chat == chat);
        }
    }

    #[test]
    fn first_runtime_reply_preserves_explicit_choices_and_pending_owners() {
        use crate::{features::draft::Edit, models::AppState};
        let changes: [fn(&mut AppState); 8] = [
            |s| {
                s.runtime
                    .set_model_override("opencode-zen", "explicit-model".into())
            },
            |s| {
                // An account the reply still lists; a removed one is replaced.
                s.auth.active_account_id = Some("kqa-loopback".into());
                s.auth.selection_epoch = Edit::default();
            },
            |s| {
                s.runtime
                    .set_model_override("opencode-zen", "temporary".into());
                s.runtime.selected_model.clear();
                s.runtime.model_override = None;
            },
            |s| s.default_runtime_edit = Edit::default(),
            |s| s.configuration_pending = true,
            |s| s.ui.project_selection_view = Edit::default(),
            |s| s.chat.pending_submission = Some(Edit::default()),
            |s| s.empty_runtime = Some(s.current_runtime_selection()),
        ];
        for change in changes {
            let mut initial = AppState::default();
            initial.auth.principal_id = Some("owner".into());
            let mut state = initial.clone();
            state.chat.input = "restored before metadata".into();
            state.chat.draft_activity.edited();
            change(&mut state);
            let runtime = state.runtime.clone();
            let account = state.auth.active_account_id.clone();
            let chat = state.chat.clone();
            refresh(&mut state, &initial, super::saved_model_bootstrap_fixture());
            assert!(state.runtime == runtime);
            assert_eq!(state.auth.active_account_id, account);
            assert!(state.chat == chat);
        }
    }

    #[test]
    fn refresh_replaces_a_removed_account_with_the_new_sign_in() {
        let mut initial = crate::models::AppState::default();
        initial.auth.principal_id = Some("owner".into());
        let mut state = initial.clone();
        state.runtime.provider = "custom".into();
        state.chat.input = "typed before the reply".into();
        state.chat.draft_activity.edited();
        state.auth.active_account_id = Some("signed-out-account".into());
        refresh(&mut state, &initial, super::saved_model_bootstrap_fixture());
        assert_eq!(
            state.auth.active_account_id.as_deref(),
            Some("kqa-loopback")
        );
        assert!(state.catalog_for("custom").is_some());
    }

    #[test]
    fn startup_refresh_rejects_another_principal_and_keeps_unassigned_edits() {
        let mut initial = crate::models::AppState::default();
        initial.auth.principal_id = Some("owner".into());
        let mut state = initial.clone();
        state.chat.input = "keep".into();
        refresh(
            &mut state,
            &initial,
            AppBootstrap {
                principal_id: Some("other".into()),
                ..Default::default()
            },
        );
        assert_eq!(state.auth.principal_id.as_deref(), Some("owner"));
        assert_eq!(state.chat.input, "keep");
        assert!(state.ui.project_load_error.is_some());
    }

    #[test]
    fn refresh_and_display_cache_cannot_replace_dirty_or_newer_configuration() {
        use kanto_contracts::configuration::Configuration;
        let exact = "未送信 👩‍💻 e\u{301}\r\n\r▎\n  final  \n";
        let saved = Configuration {
            revision: 4,
            machine_name: Some("Saved name".into()),
            ..Default::default()
        };
        let mut initial = crate::models::AppState::default();
        initial.auth.principal_id = Some("owner".into());
        initial.machine_name = saved.machine_name.clone().unwrap();
        initial.preferences = saved.preferences.clone();
        initial.configuration = Some(saved.clone());
        let mut state = initial.clone();
        state.machine_name = exact.into();
        state.preferences.prompts.set_personal_text(
            kanto_contracts::configuration::SISYPHUS_AGENT_ID,
            exact.into(),
        );
        let mut newer = saved.clone();
        newer.revision = 5;
        newer.machine_name = Some("Remote name".into());
        let bootstrap = AppBootstrap {
            principal_id: Some("owner".into()),
            configuration: Some(newer),
            ..Default::default()
        };
        let cached = super::display_cache(&state, bootstrap.clone().into(), "owner").unwrap();
        assert_eq!(cached.machine_name.as_bytes(), exact.as_bytes());
        refresh(&mut state, &initial, bootstrap);
        assert_eq!(state.machine_name.as_bytes(), exact.as_bytes());
        assert_eq!(
            state
                .preferences
                .prompts
                .personal_text(kanto_contracts::configuration::SISYPHUS_AGENT_ID)
                .as_bytes(),
            exact.as_bytes()
        );
        assert_eq!(state.configuration, initial.configuration);
        let mut current = initial.clone();
        current.configuration.as_mut().unwrap().revision = 6;
        refresh(
            &mut current,
            &initial,
            AppBootstrap {
                principal_id: Some("owner".into()),
                configuration: Some(saved),
                ..Default::default()
            },
        );
        assert_eq!(current.configuration.as_ref().unwrap().revision, 6);
    }

    #[test]
    fn cache_omits_configuration_and_runtime_catalogs() {
        let bootstrap = super::saved_model_bootstrap_fixture();
        let raw = encode_bootstrap(&bootstrap.into()).unwrap();
        let json: serde_json::Value = serde_json::from_str(&raw).unwrap();
        for private in [
            "configuration",
            "binding",
            "accounts",
            "catalogs",
            "selection",
            "selected_project",
            "chats",
            "extensions",
        ] {
            assert!(json.get(private).is_none());
        }
    }

    #[test]
    fn bootstrap_cache_round_trips_and_ignores_garbage() {
        let bootstrap = AppBootstrap {
            principal_id: Some("principal-1".to_owned()),
            ..Default::default()
        };
        let raw = encode_bootstrap(&bootstrap.into()).expect("serialize bootstrap");
        let restored = cached_bootstrap(&raw).expect("deserialize bootstrap");
        assert_eq!(restored.principal_id.as_deref(), Some("principal-1"));
        assert!(cached_bootstrap("not-json").is_none());
        assert_eq!(cache_scope("machine-7"), "bootstrap::machine-7");
    }
}
