//! The choices a chat's composer offers: agent, model, effort, access and project.
//! Each call uses the client function the web composer uses and applies the
//! same rules, so the lists and what gets saved match the web.

use crate::api::{
    AccessChoice, AgentChoice, ChatRuntime, ContextUsage, EffortOption, ModelChoice, ModelMenu,
    PhoneModelProtocol, PhoneModelSelection, ProjectChoice, ProjectToolCountsView, ProviderModels,
    SpeedChoice,
};
use crate::machines::{self, describe};
use futures_util::{stream, StreamExt};
use kanto_client::{
    configuration::ConfigurationConnection,
    conversations::ConversationConnection,
    iroh::IrohConnection,
    projects::ProjectConnection,
    providers::{ProviderAccountsConnection, ProviderCatalogConnection},
};
use kanto_contracts::{
    conversations::sessions::{ChatRuntimeSelection, StoredProject},
    projects::{
        ForgetProject, ProjectDirectory, ProjectSelection, ProjectTarget, RelocateProject,
        RenameProject, SavedProjectIdentity,
    },
    providers::{
        catalog::{CatalogModelView, ModelProtocol},
        inventory::all_providers,
        pools::ModelSelection,
        SpeedVariant, ThinkingVariant,
    },
    runs::access::AccessScope,
};
use kanto_frontend_shared::presentation::runtime_selection::is_ready;
use std::collections::BTreeSet;

const MENU_CONCURRENCY: usize = 6;

const EFFORTS: [ThinkingVariant; 8] = [
    ThinkingVariant::Default,
    ThinkingVariant::None,
    ThinkingVariant::Minimal,
    ThinkingVariant::Low,
    ThinkingVariant::Medium,
    ThinkingVariant::High,
    ThinkingVariant::XHigh,
    ThinkingVariant::Max,
];

/// The agents the runtime has configured, main and sub agents alike.
pub(crate) async fn agents(machine_id: String) -> Result<Vec<AgentChoice>, String> {
    let connection = machines::connection(&machine_id)?;
    let configuration = connection.load_configuration().await.map_err(describe)?;
    Ok(configuration
        .agents
        .into_iter()
        .map(|agent| AgentChoice {
            id: agent.id,
            name: agent.name,
            is_main_agent: agent.is_main_agent,
            is_subagent: agent.is_subagent,
            default_effort_label: effort_label(&agent.default_thinking_variant),
            default_effort: effort_from_label(&agent.default_thinking_variant)
                .map_or(agent.default_thinking_variant, |variant| {
                    effort_key(variant).to_owned()
                }),
        })
        .collect())
}

/// The conversation models the web's model menu lists, provider by provider.
pub(crate) async fn model_menu(machine_id: String) -> Result<ModelMenu, String> {
    let connection = machines::connection(&machine_id)?;
    load_menu(&connection).await.map(|(menu, _)| menu)
}

/// The agent, model, effort and access a chat runs with, or None before it has any.
pub(crate) async fn chat_runtime(
    machine_id: String,
    chat_id: i64,
) -> Result<Option<ChatRuntime>, String> {
    let connection = machines::connection(&machine_id)?;
    let runtime = connection
        .load_chat_runtime(chat_id)
        .await
        .map_err(describe)?;
    let Some(runtime) = runtime else {
        return Ok(None);
    };
    Ok(Some(ChatRuntime {
        agent_id: runtime.agent_id,
        provider_id: runtime.provider_id,
        model_id: runtime.model_id,
        model_selection: runtime.model_selection.map(Into::into),
        effort: effort_key(runtime.thinking_variant).to_owned(),
        access: access_choice(runtime.access_scope.unwrap_or_default()),
        project: read_chat_project(&connection, chat_id).await?,
    }))
}

/// Saves agent, model and effort. Only an explicit model pick replaces the saved route.
pub(crate) async fn save_chat_runtime(
    machine_id: String,
    chat_id: i64,
    agent_id: String,
    provider_id: String,
    model_id: String,
    effort: String,
    model_selection: Option<PhoneModelSelection>,
) -> Result<(), String> {
    let thinking_variant = parse_effort(&effort)?;
    let connection = machines::connection(&machine_id)?;
    let current = connection
        .load_chat_runtime(chat_id)
        .await
        .map_err(describe)?;
    let model_selection = model_selection.map(Into::into).or_else(|| {
        current
            .as_ref()
            .and_then(|runtime| runtime.model_selection.clone())
    });
    connection
        .save_chat_runtime(ChatRuntimeSelection {
            access_scope: None,
            model_selection,
            chat_id,
            agent_id,
            provider_id,
            model_id,
            thinking_variant,
            worktree: current.and_then(|runtime| runtime.worktree),
        })
        .await
        .map_err(describe)
}

/// Sets the access of a chat for its next send.
pub(crate) async fn save_chat_access(
    machine_id: String,
    chat_id: i64,
    access: AccessChoice,
) -> Result<(), String> {
    let connection = machines::connection(&machine_id)?;
    connection
        .save_chat_access(chat_id, access_scope(access))
        .await
        .map_err(describe)
}

/// The projects a chat can open in: saved projects as "p:<id>" and registered
/// directories as "d:<id>". The default entry is the UI's, with the value "".
pub(crate) async fn projects(machine_id: String) -> Result<Vec<ProjectChoice>, String> {
    let connection = machines::connection(&machine_id)?;
    let saved = connection.list_projects().await.map_err(describe)?;
    let registered = connection.projects().await.map_err(describe)?;
    let made_by = |record_id: Option<i64>| {
        saved
            .iter()
            .find(|project| Some(project.id) == record_id)
            .and_then(|project| project.made_by.clone())
    };
    let directories: Vec<ProjectChoice> = registered
        .iter()
        .map(|directory| ProjectChoice {
            value: format!("d:{}", directory.id),
            label: directory.label.clone(),
            project_id: directory.record_id,
            directory_id: Some(directory.id.clone()),
            path: Some(directory.path.clone()),
            made_by: made_by(directory.record_id),
        })
        .collect();
    Ok(saved
        .into_iter()
        .map(|project| {
            let directory = registered
                .iter()
                .find(|directory| directory.record_id == Some(project.id));
            saved_choice(project, directory)
        })
        .chain(directories)
        .collect())
}

fn saved_choice(record: StoredProject, directory: Option<&ProjectDirectory>) -> ProjectChoice {
    ProjectChoice {
        value: format!("p:{}", record.id),
        label: record.title,
        project_id: Some(record.id),
        directory_id: directory.map(|directory| directory.id.clone()),
        path: directory
            .map(|directory| directory.path.clone())
            .or(record.location),
        made_by: record.made_by,
    }
}

fn selected_project(selection: ProjectSelection) -> Option<ProjectChoice> {
    selection
        .record
        .map(|record| saved_choice(record, selection.directory.as_ref()))
}

/// Renames a saved project. The expected title is the one the page showed, so a
/// rename made elsewhere first is refused instead of overwritten.
pub(crate) async fn rename_project(
    machine_id: String,
    project_id: i64,
    directory_id: String,
    expected_title: String,
    title: String,
) -> Result<ProjectChoice, String> {
    let connection = machines::connection(&machine_id)?;
    let selection = connection
        .rename_project(RenameProject {
            project: SavedProjectIdentity {
                project_id,
                directory_id,
            },
            expected_title,
            title,
        })
        .await
        .map_err(describe)?;
    selected_project(selection).ok_or_else(|| "The project wasn't renamed.".to_owned())
}

/// Points a saved project at the folder it was moved to on the machine. The
/// expected path is the one the page showed, so a move made elsewhere first
/// is refused instead of overwritten. Files never move.
pub(crate) async fn relocate_project(
    machine_id: String,
    project_id: i64,
    directory_id: String,
    expected_path: String,
    path: String,
) -> Result<ProjectChoice, String> {
    let connection = machines::connection(&machine_id)?;
    let selection = connection
        .relocate_project(RelocateProject {
            project: SavedProjectIdentity {
                project_id,
                directory_id,
            },
            expected_path,
            path,
        })
        .await
        .map_err(describe)?;
    selected_project(selection).ok_or_else(|| "The project wasn't moved.".to_owned())
}

/// How many hooks and skills a saved project has of its own.
pub(crate) async fn project_tool_counts(
    machine_id: String,
    project_id: i64,
    directory_id: String,
) -> Result<ProjectToolCountsView, String> {
    let counts = machines::connection(&machine_id)?
        .project_tool_counts(SavedProjectIdentity {
            project_id,
            directory_id,
        })
        .await
        .map_err(describe)?;
    Ok(ProjectToolCountsView {
        hooks: u32::try_from(counts.hooks).unwrap_or(u32::MAX),
        skills: counts.skills,
        skills_truncated: counts.skills_truncated,
    })
}

/// Takes a saved project off the list. Its chats and files stay.
pub(crate) async fn forget_project(
    machine_id: String,
    project_id: i64,
    directory_id: String,
) -> Result<(), String> {
    machines::connection(&machine_id)?
        .forget_project(ForgetProject {
            project: SavedProjectIdentity {
                project_id,
                directory_id,
            },
            expected_visible: true,
        })
        .await
        .map_err(describe)?;
    Ok(())
}

/// Opens a project for a chat. The value is one the projects call returned, or "".
pub(crate) async fn open_project(
    machine_id: String,
    chat_id: i64,
    value: String,
) -> Result<Option<ProjectChoice>, String> {
    let target = project_target(&value)?;
    let connection = machines::connection(&machine_id)?;
    let selection = connection
        .open_project(target, Some(chat_id))
        .await
        .map_err(describe)?;
    Ok(selected_project(selection))
}

/// The line under the greeting, or None when the chat can send.
pub(crate) async fn greeting_hint(
    machine_id: String,
    chat_id: i64,
) -> Result<Option<String>, String> {
    let connection = machines::connection(&machine_id)?;
    let (menu, connected) = load_menu(&connection).await?;
    let runtime = match chat_id {
        0 => None,
        _ => connection
            .load_chat_runtime(chat_id)
            .await
            .map_err(describe)?
            .map(|runtime| (runtime.provider_id, runtime.model_id)),
    };
    let (provider, model) = match runtime {
        Some(runtime) => runtime,
        None => connection
            .load_default_runtime()
            .await
            .map_err(describe)?
            .map(|runtime| (runtime.provider_id, runtime.model_id))
            .unwrap_or_default(),
    };
    Ok(greeting_line(&menu.accounts, &connected, &provider, &model).map(str::to_owned))
}

/// Reads the catalog of each ready account without combining accounts.
async fn load_menu(connection: &IrohConnection) -> Result<(ModelMenu, BTreeSet<String>), String> {
    let providers: Vec<_> = all_providers().into_iter().cloned().collect();
    let mut rosters = stream::iter(providers)
        .map(|provider| async move {
            let accounts = connection
                .list_provider_accounts(provider.id.to_owned())
                .await;
            (provider, accounts)
        })
        .buffered(MENU_CONCURRENCY);
    let mut accounts = Vec::new();
    let mut connected = BTreeSet::new();
    let mut roster_error = None;
    let mut unavailable_providers = Vec::new();
    let mut roster_read = false;
    while let Some((provider, result)) = rosters.next().await {
        match result {
            Ok(rows) => {
                roster_read = true;
                if rows.iter().any(is_ready) {
                    connected.insert(provider.id.to_owned());
                }
                accounts.extend(rows.into_iter().map(|account| (provider.clone(), account)));
            }
            Err(error) => {
                unavailable_providers.push(provider.id.to_owned());
                roster_error = Some(error);
            }
        }
    }
    if !roster_read {
        if let Some(error) = roster_error {
            return Err(describe(error));
        }
    }

    let accounts = stream::iter(accounts)
        .map(|(provider, account)| async move {
            let ready = is_ready(&account);
            let catalog = if ready {
                connection
                    .list_provider_models(provider.id.to_owned(), account.id.clone())
                    .await
                    .ok()
            } else {
                None
            };
            // A ready account without a revision has an unavailable catalog.
            let catalog_revision = catalog.as_ref().map(|catalog| catalog.revision);
            let models = catalog
                .into_iter()
                .flat_map(|catalog| catalog.models)
                .filter(|model| model.is_conversation())
                .map(|model| model_choice(&model))
                .collect();
            ProviderModels {
                provider_id: provider.id.to_owned(),
                logo_svg: Some(provider.logo_svg.to_owned()),
                account_id: account.id,
                account_label: account.label,
                ready,
                catalog_revision,
                models,
            }
        })
        .buffered(MENU_CONCURRENCY)
        .collect()
        .await;
    Ok((
        ModelMenu {
            accounts,
            unavailable_providers,
        },
        connected,
    ))
}

macro_rules! model_selection_conversion {
    ($from:ident, $to:ident, $protocol_from:ident, $protocol_to:ident) => {
        impl From<$protocol_from> for $protocol_to {
            fn from(value: $protocol_from) -> Self {
                match value {
                    $protocol_from::OpenAiCompatible => Self::OpenAiCompatible,
                    $protocol_from::OpenAiResponses => Self::OpenAiResponses,
                    $protocol_from::AnthropicMessages => Self::AnthropicMessages,
                    $protocol_from::AlibabaChatCompletions => Self::AlibabaChatCompletions,
                    $protocol_from::RadiusMessages => Self::RadiusMessages,
                    $protocol_from::ClaudeAgentSdk => Self::ClaudeAgentSdk,
                }
            }
        }
        impl From<$from> for $to {
            fn from(value: $from) -> Self {
                match value {
                    $from::Direct {
                        provider_id,
                        account_id,
                        model_id,
                        protocol,
                    } => Self::Direct {
                        provider_id,
                        account_id,
                        model_id,
                        protocol: protocol.into(),
                    },
                    $from::PoolAlias {
                        pool_id,
                        alias_id,
                        revision,
                    } => Self::PoolAlias {
                        pool_id,
                        alias_id,
                        revision,
                    },
                }
            }
        }
    };
}

model_selection_conversion!(
    ModelSelection,
    PhoneModelSelection,
    ModelProtocol,
    PhoneModelProtocol
);
model_selection_conversion!(
    PhoneModelSelection,
    ModelSelection,
    PhoneModelProtocol,
    ModelProtocol
);

fn model_choice(model: &CatalogModelView) -> ModelChoice {
    ModelChoice {
        id: model.id.clone(),
        label: model.label.clone(),
        protocol: model.protocol.into(),
        input_modalities: model.capabilities.input_modalities.value().cloned(),
        output_modalities: model.capabilities.output_modalities.value().cloned(),
        context_window: model.capabilities.context_window.value().copied(),
        max_input_tokens: model.capabilities.max_input_tokens.value().copied(),
        max_output_tokens: model.capabilities.max_output_tokens.value().copied(),
        supports_forced_tool_choice: model.supports_forced_tool_choice,
        efforts: efforts_for(model),
        notice: model.selection_notice.clone(),
        speed_variants: speed_choices(model),
    }
}

/// The words for an effort key, as the web's effort list shows them.
fn effort_label(key: &str) -> String {
    parse_effort(key).map_or_else(|_| key.to_owned(), |variant| variant.label().to_owned())
}

/// The effort choices for a model: Default, then the model's reasoning variants.
/// Only models that support reasoning with a wire format offer any.
fn efforts_for(model: &CatalogModelView) -> Vec<EffortOption> {
    let Some(reasoning) = model
        .capabilities
        .reasoning
        .value()
        .filter(|reasoning| reasoning.supported && reasoning.wire_format.value().is_some())
    else {
        return Vec::new();
    };
    std::iter::once(ThinkingVariant::Default)
        .chain(reasoning.variants.iter().copied())
        .map(|variant| EffortOption {
            key: effort_key(variant).to_owned(),
            label: variant.label().to_owned(),
        })
        .collect()
}

/// The speed choices a model accepts, keyed the way the phone's Speed menu sends them.
fn speed_choices(model: &CatalogModelView) -> Vec<SpeedChoice> {
    model
        .speed_variants
        .iter()
        .map(|variant| SpeedChoice {
            key: speed_key(*variant).to_owned(),
            label: variant.label().to_owned(),
        })
        .collect()
}

/// The key a speed variant travels under on the phone.
fn speed_key(variant: SpeedVariant) -> &'static str {
    match variant {
        SpeedVariant::Default => "default",
        SpeedVariant::Normal => "normal",
        SpeedVariant::Fast => "fast",
    }
}

/// The speed a key names. An unknown key means the model default.
pub(crate) fn parse_speed(key: &str) -> SpeedVariant {
    match key {
        "normal" => SpeedVariant::Normal,
        "fast" => SpeedVariant::Fast,
        _ => SpeedVariant::Default,
    }
}

/// The greeting's line, as the web's mobile greeting picks it.
fn greeting_line(
    menu: &[ProviderModels],
    connected: &BTreeSet<String>,
    provider: &str,
    model: &str,
) -> Option<&'static str> {
    let has_models = |entry: &ProviderModels| !entry.models.is_empty();
    let any_catalog = menu
        .iter()
        .any(|entry| connected.contains(&entry.provider_id) && has_models(entry));
    let available = connected.contains(provider)
        && menu.iter().any(|entry| {
            entry.provider_id == provider && entry.models.iter().any(|m| m.id == model)
        });
    if !available
        && menu.iter().any(|entry| {
            (entry.provider_id == provider || !any_catalog)
                && entry.ready
                && entry.catalog_revision.is_none()
        })
    {
        return None;
    }
    if !any_catalog {
        Some("Connect a model provider in Settings to start chatting.")
    } else if !available {
        Some("The selected model is unavailable. Choose another model above.")
    } else {
        None
    }
}

/// The chat's context window and what its turns have cost, for the sheet's footer.
pub(crate) async fn context_usage(
    machine_id: String,
    chat_id: i64,
) -> Result<Option<ContextUsage>, String> {
    let connection = machines::connection(&machine_id)?;
    let usage = connection
        .load_chat_context_usage(chat_id)
        .await
        .map_err(describe)?;
    Ok(usage.map(|usage| ContextUsage {
        used_tokens: usage.input_tokens,
        context_window: usage.context_window,
        cost: sum_costs(&[
            usage.input_cost,
            usage.output_cost,
            usage.cache_read_cost,
            usage.cache_write_cost,
        ]),
    }))
}

/// The sum of the priced parts, or None when no part is priced.
fn sum_costs(parts: &[Option<f64>]) -> Option<f64> {
    let priced: Vec<f64> = parts.iter().flatten().copied().collect();
    (!priced.is_empty()).then(|| priced.iter().sum())
}

async fn read_chat_project(
    connection: &impl ConversationConnection,
    chat_id: i64,
) -> Result<Option<ProjectChoice>, String> {
    Ok(selected_project(
        crate::workspace::chat_project(connection, chat_id).await?,
    ))
}

/// The saved project or the chat's private workspace, if one has been prepared.
pub(crate) async fn chat_project(
    machine_id: String,
    chat_id: i64,
) -> Result<Option<ProjectChoice>, String> {
    if chat_id <= 0 {
        return Ok(None);
    }
    let connection = machines::connection(&machine_id)?;
    if let Some(project) = read_chat_project(&connection, chat_id).await? {
        return Ok(Some(project));
    }
    let workspace = connection.chat_workspace(chat_id).await.map_err(describe)?;
    Ok(workspace.map(|workspace| ProjectChoice {
        value: String::new(),
        label: "Auto".to_owned(),
        project_id: None,
        directory_id: Some(workspace.directory_id),
        path: Some(workspace.path),
        made_by: None,
    }))
}

/// The key the Dart side and the saved runtime share for an effort.
pub(crate) fn effort_key(variant: ThinkingVariant) -> &'static str {
    match variant {
        ThinkingVariant::Default => "default",
        ThinkingVariant::None => "none",
        ThinkingVariant::Minimal => "minimal",
        ThinkingVariant::Low => "low",
        ThinkingVariant::Medium => "medium",
        ThinkingVariant::High => "high",
        ThinkingVariant::XHigh => "x_high",
        ThinkingVariant::Max => "max",
    }
}

pub(crate) fn effort_from_label(label: &str) -> Option<ThinkingVariant> {
    EFFORTS.into_iter().find(|variant| variant.label() == label)
}

pub(crate) fn parse_effort(key: &str) -> Result<ThinkingVariant, String> {
    EFFORTS
        .into_iter()
        .find(|variant| effort_key(*variant) == key)
        .ok_or_else(|| format!("unknown effort {key}"))
}

pub(crate) fn access_choice(scope: AccessScope) -> AccessChoice {
    match scope {
        AccessScope::ReadOnly => AccessChoice::ReadOnly,
        AccessScope::WorkspaceWrite => AccessChoice::WorkspaceWrite,
        AccessScope::AutoReview => AccessChoice::AutoReview,
        AccessScope::FullAccess => AccessChoice::FullAccess,
    }
}

fn access_scope(choice: AccessChoice) -> AccessScope {
    match choice {
        AccessChoice::ReadOnly => AccessScope::ReadOnly,
        AccessChoice::WorkspaceWrite => AccessScope::WorkspaceWrite,
        AccessChoice::AutoReview => AccessScope::AutoReview,
        AccessChoice::FullAccess => AccessScope::FullAccess,
    }
}

/// The web's project menu values: "" is the default, "p:<id>" a saved project,
/// "d:<id>" a registered directory.
fn project_target(value: &str) -> Result<ProjectTarget, String> {
    if value.is_empty() {
        return Ok(ProjectTarget::Default);
    }
    if let Some(id) = value.strip_prefix("p:") {
        let id = id
            .parse::<i64>()
            .map_err(|_| format!("bad project {value}"))?;
        return Ok(ProjectTarget::Saved(id));
    }
    if let Some(id) = value.strip_prefix("d:") {
        return Ok(ProjectTarget::Registered(id.to_owned()));
    }
    Err(format!("bad project {value}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_effort_key_parses_back_to_its_variant() {
        for variant in EFFORTS {
            assert_eq!(parse_effort(effort_key(variant)), Ok(variant));
        }
        assert!(parse_effort("turbo").is_err());
    }

    #[test]
    fn equal_project_labels_keep_distinct_selections_and_paths() {
        for (id, directory, path) in [(7, "a", "/first/work"), (8, "b", "/second/work")] {
            let choice = selected_project(ProjectSelection {
                record: Some(StoredProject {
                    made_by: None,
                    id,
                    title: "Work".into(),
                    location: None,
                }),
                directory: Some(ProjectDirectory {
                    id: directory.into(),
                    label: "Work".into(),
                    path: path.into(),
                    record_id: Some(id),
                }),
            })
            .unwrap();
            assert_eq!(
                (
                    choice.value,
                    choice.project_id,
                    choice.directory_id.as_deref(),
                    choice.path.as_deref()
                ),
                (format!("p:{id}"), Some(id), Some(directory), Some(path))
            );
        }
    }

    #[test]
    fn project_values_map_to_the_targets_the_web_opens() {
        assert_eq!(project_target(""), Ok(ProjectTarget::Default));
        assert_eq!(project_target("p:7"), Ok(ProjectTarget::Saved(7)));
        assert_eq!(
            project_target("d:/home/me/work"),
            Ok(ProjectTarget::Registered("/home/me/work".to_owned()))
        );
        assert!(project_target("x:1").is_err());
    }
}
