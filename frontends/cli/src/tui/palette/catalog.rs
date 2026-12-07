//! Turn actual typed client responses into scoped choices. No fixture catalogs.
use super::{Choice, PickerContext, PickerCursor, PickerScope};
use crate::access::NextRunAccess;
use crate::tui::projection::{PickerKind, UiIntent, WorkbenchSection};
use kanto_client::connection::ClientError;
use kanto_contracts::{
    attachments::Attachment,
    bots::Bot,
    configuration::StoredAgent,
    conversations::{
        browse::{ChatCursor, ChatGroup, ChatPage},
        sessions::StoredProject,
    },
    projects::{ProjectDirectory, ProjectTarget},
    providers::{
        accounts::ProviderAccountView,
        catalog::{AccountCatalog, ModelProtocol},
        ThinkingVariant,
    },
    runs::access::AccessScope,
};
use kanto_frontend_shared::commands::shortcuts::ShortcutAction;

mod commands;
pub(super) use commands::{command_choices, reference_choices, slash_choices};
pub(in crate::tui) use commands::{mounted_shortcuts, slash_command, slash_needs_input};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ModelPin {
    pub provider_id: String,
    pub account_id: String,
    pub model_id: String,
    pub catalog_revision: i64,
    pub protocol: ModelProtocol,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PaletteAction {
    Intent(UiIntent),
    Shortcut(ShortcutAction),
    OpenBot(String),
    BrowseChats(ChatGroup),
    SelectProject(ProjectTarget),
    OpenFolder,
    SelectModel(ModelPin),
    SelectAgent(String),
    SelectEffort {
        model: ModelPin,
        effort: ThinkingVariant,
    },
    SelectAccess(NextRunAccess),
    /// `None` is this computer; `Some` names a paired machine.
    SelectMachine(Option<String>),
    Attach(Attachment),
    CompleteSlash {
        name: &'static str,
        source_revision: u64,
    },
}

pub(crate) struct AccountModels {
    pub account: ProviderAccountView,
    pub catalog: Result<AccountCatalog, ClientError>,
}
#[derive(Default)]
pub(crate) struct ModelData {
    pub accounts: Vec<AccountModels>,
    pub errors: Vec<(String, ClientError)>,
}
pub(super) struct ModelLabel {
    pub provider: String,
    pub account: String,
    pub id: String,
    pub label: String,
}

impl ModelData {
    pub(super) fn display_labels(&self) -> Vec<ModelLabel> {
        self.accounts
            .iter()
            .filter_map(|row| row.catalog.as_ref().ok())
            .flat_map(|catalog| {
                catalog
                    .models
                    .iter()
                    .filter(|model| model.is_conversation() && !model.label.is_empty())
                    .map(|model| ModelLabel {
                        provider: catalog.provider_id.clone(),
                        account: catalog.account_id.clone(),
                        id: model.id.clone(),
                        label: model.label.clone(),
                    })
            })
            .collect()
    }
}

pub(crate) enum PickerData {
    Chats(ChatPage),
    SidebarChats(ChatPage, kanto_contracts::runs::history::RunPage),
    Projects(Vec<ProjectDirectory>),
    ProjectRecords(Vec<StoredProject>),
    Models(ModelData),
    Agents(Vec<StoredAgent>),
    Effort {
        pin: ModelPin,
        data: AccountModels,
    },
    Attachments(Vec<Attachment>),
    Bots(Vec<Bot>),
    SidebarBots(
        Vec<Bot>,
        Vec<crate::tui::sidebar::BotChat>,
        Option<ChatCursor>,
    ),
}

const CHAT_PAGE_CHANGED: &str = "Chats changed. Press F5 to start over.";

impl super::Palette {
    pub(crate) fn machine_feedback(&mut self, message: Option<String>) -> bool {
        let Some(active) = &mut self.active else {
            return false;
        };
        if active.ticket.scope != PickerKind::Machines.into() {
            return false;
        }
        active.action_error = message;
        self.update_hint();
        true
    }

    /// Same filtered/scrolling projection as rows(), without parsing labels.
    pub(crate) fn sidebar_chat_id(&self, row: usize) -> Option<i64> {
        let active = self.active.as_ref()?;
        let first = self.state()?.first;
        let choice = &active.choices[*active.filtered.get(first + row)?];
        match choice.action {
            Some(PaletteAction::Intent(UiIntent::OpenChat(id))) => Some(id),
            _ => None,
        }
    }

    pub(crate) fn sidebar_bot_id(&self, row: usize) -> Option<&str> {
        let active = self.active.as_ref()?;
        let first = self.state()?.first;
        let choice = &active.choices[*active.filtered.get(first + row)?];
        match &choice.action {
            Some(PaletteAction::OpenBot(id)) => Some(id),
            _ => None,
        }
    }

    pub(crate) fn sidebar_reload(&mut self) -> Option<super::PickerRequest> {
        if self.active.as_ref()?.error.as_deref() == Some(CHAT_PAGE_CHANGED) {
            return None;
        }
        let query = self.state()?.query.clone();
        self.next_query_generation();
        let active = self.active.as_mut()?;
        active.ticket.query = self.query;
        let query = match active.ticket.scope {
            PickerScope::Picker(PickerKind::Chats) => {
                super::PickerQuery::Chats(kanto_contracts::conversations::browse::ChatPageRequest {
                    group: active.context.chat_group.clone(),
                    query,
                    after: active.chat_after.clone(),
                    limit: 10,
                })
            }
            PickerScope::Bots => super::PickerQuery::SidebarBots(active.chat_after.clone()),
            PickerScope::Picker(PickerKind::Projects) => super::PickerQuery::ProjectRecords,
            _ => return None,
        };
        active.loading = true;
        active.error = None;
        Some(super::PickerRequest {
            ticket: active.ticket.clone(),
            query,
        })
    }

    pub(crate) fn sidebar_status(&self) -> &str {
        let Some(active) = &self.active else {
            return "";
        };
        if active.loading {
            return "";
        }
        if let Some(error) = &active.error {
            return if active.filtered.is_empty() || error == CHAT_PAGE_CHANGED {
                error
            } else {
                ""
            };
        }
        self.status()
    }

    pub(crate) fn sidebar_read_failed(
        &mut self,
        ticket: &super::PickerTicket,
        error: &ClientError,
    ) -> bool {
        let Some(active) = &mut self.active else {
            return false;
        };
        if !active.ticket.matches(ticket) {
            return false;
        }
        active.loading = false;
        log::debug!("{error} (reading the sidebar)");
        if *error == ClientError::Conflict && active.chat_after.is_some() {
            active.error = Some(CHAT_PAGE_CHANGED.into());
            active.next = None;
            return true;
        }
        active.error = Some(active.ticket.scope.load_failure(false).into());
        if error.definitely_rejected() {
            active.choices.clear();
            active.filtered.clear();
            active.next = None;
        }
        true
    }

    pub(crate) fn sidebar_loading(&self) -> bool {
        self.active.as_ref().is_some_and(|active| active.loading)
    }
}

fn bot_chat_detail(chat: &crate::tui::sidebar::BotChat) -> String {
    if matches!(
        chat.status,
        kanto_frontend_shared::presentation::row_status::RowStatus::Idle
            | kanto_frontend_shared::presentation::row_status::RowStatus::Done
    ) {
        chat.chat.title.clone()
    } else {
        format!("{} · {}", chat.chat.title, chat.status.label())
    }
}

/// This computer plus every paired machine, marking the one this terminal is on.
/// Reads this device's pairing records only; no machine is contacted to list them.
pub(super) fn machine_choices(context: &PickerContext) -> anyhow::Result<Vec<Choice>> {
    let machines = kanto_client::machines_client::list_machines()?;
    Ok(machine_rows(context, machines))
}

fn machine_rows(
    context: &PickerContext,
    machines: Vec<kanto_contracts::machines::SavedMachine>,
) -> Vec<Choice> {
    let detail = |machine: &Option<String>, kind: &str| {
        let mut detail = kind.to_owned();
        if context.machine == *machine {
            detail.push_str(" · current");
        }
        if context.open_elsewhere.contains(machine) {
            detail.push_str(" · drafts or running work open");
        }
        detail
    };
    let mut choices = vec![Choice::new(
        crate::tui::machines::THIS_COMPUTER,
        detail(&None, "Where this terminal runs"),
        Some(PaletteAction::SelectMachine(None)),
    )];
    if machines.is_empty() {
        choices.push(Choice::new(
            "No paired machines",
            "Pair one with `kanto machines pair`",
            None,
        ));
    }
    for saved in machines {
        let id = Some(saved.profile.id);
        choices.push(Choice::new(
            saved.profile.label,
            detail(&id, "Paired machine"),
            Some(PaletteAction::SelectMachine(id)),
        ));
    }
    choices
}

pub(super) fn access_choices(chat_id: i64) -> Vec<Choice> {
    [
        (
            AccessScope::ReadOnly,
            "Read only",
            "Reads files. Changes nothing",
        ),
        (
            AccessScope::WorkspaceWrite,
            "Workspace write",
            "Asks outside the project",
        ),
        (AccessScope::AutoReview, "Auto-review", "Reviewed"),
        (AccessScope::FullAccess, "Full access", "Never asks"),
    ]
    .into_iter()
    .map(|(scope, label, detail)| {
        Choice::new(
            label,
            detail,
            (chat_id >= 0).then_some(PaletteAction::SelectAccess(NextRunAccess {
                chat_id,
                requested: Some(scope),
            })),
        )
    })
    .collect()
}

pub(super) fn choices(
    data: PickerData,
    scope: PickerScope,
    context: &PickerContext,
) -> Result<(Vec<Choice>, Option<PickerCursor>), ClientError> {
    let mut next = None;
    let choices = match (scope, data) {
        (
            PickerScope::Picker(PickerKind::Chats),
            PickerData::Chats(page) | PickerData::SidebarChats(page, _),
        ) => {
            if page.chats.len() > 10 || page.chats.iter().any(|chat| chat.id <= 0) {
                return Err(ClientError::InvalidResponse);
            }
            next = page.next.map(PickerCursor::Chats);
            page.chats
                .into_iter()
                .map(|chat| {
                    Choice::new(
                        chat.title,
                        format!("Chat {} · {}", chat.id, chat.updated_at),
                        Some(PaletteAction::Intent(UiIntent::OpenChat(chat.id))),
                    )
                })
                .collect()
        }
        (PickerScope::Picker(PickerKind::Projects), PickerData::ProjectRecords(projects))
            if context.navigation =>
        {
            let mut rows = Vec::with_capacity(projects.len() + 2);
            for project in projects {
                if project.id <= 0 {
                    return Err(ClientError::InvalidResponse);
                }
                rows.push(Choice::new(
                    project.title,
                    project
                        .location
                        .unwrap_or_else(|| "No directory bound".into()),
                    Some(PaletteAction::BrowseChats(ChatGroup::Project(project.id))),
                ));
            }
            rows.extend([
                Choice::new(
                    "All chats",
                    "Search chats",
                    Some(PaletteAction::BrowseChats(ChatGroup::All)),
                ),
                Choice::new(
                    "Unassigned",
                    "Chats without a project",
                    Some(PaletteAction::BrowseChats(ChatGroup::Unassigned)),
                ),
            ]);
            rows
        }
        (PickerScope::Picker(PickerKind::Projects), PickerData::Projects(projects))
            if !context.navigation =>
        {
            let mut rows = vec![Choice::new(
                "Let the agent pick",
                "",
                Some(PaletteAction::SelectProject(ProjectTarget::Default)),
            )];
            for project in projects {
                if project.id.is_empty() {
                    return Err(ClientError::InvalidResponse);
                }
                rows.push(Choice::new(
                    project.label,
                    project.path,
                    Some(PaletteAction::SelectProject(ProjectTarget::Registered(
                        project.id,
                    ))),
                ));
            }
            rows
        }
        (PickerScope::Picker(PickerKind::Agents), PickerData::Agents(agents)) => {
            if agents.iter().any(|agent| agent.id.is_empty()) {
                return Err(ClientError::InvalidResponse);
            }
            agents
                .into_iter()
                .map(|agent| {
                    Choice::new(
                        agent.name,
                        format!(
                            "{} · {}/{}{}",
                            agent.description,
                            agent.provider,
                            agent.model,
                            if agent.is_main_agent {
                                ""
                            } else {
                                " · Main role disabled"
                            }
                        ),
                        (agent.is_main_agent && !agent.id.is_empty())
                            .then_some(PaletteAction::SelectAgent(agent.id)),
                    )
                })
                .collect()
        }
        (PickerScope::Picker(PickerKind::Models), PickerData::Models(data)) => {
            if data
                .accounts
                .iter()
                .any(|row| !context.provider_ids.contains(&row.account.provider_id))
                || data
                    .errors
                    .iter()
                    .any(|(provider, _)| !context.provider_ids.contains(provider))
            {
                return Err(ClientError::InvalidResponse);
            }
            model_choices(data)
        }
        (PickerScope::Picker(PickerKind::Effort), PickerData::Effort { pin, data }) => {
            if context.model.as_ref() != Some(&pin) {
                return Err(ClientError::InvalidResponse);
            }
            effort_choices(pin, data)?
        }
        (PickerScope::Picker(PickerKind::Attachments), PickerData::Attachments(attachments)) => {
            let mut rows = vec![Choice::new(
                "Upload files",
                "Use kanto attachments --upload PATH",
                None,
            )];
            let project = context
                .project
                .as_deref()
                .ok_or(ClientError::InvalidRequest)?;
            // The typed API exposes an after-ID, not a has-more flag. Offer an
            // explicit next-page read after every nonempty page; EOF is honest.
            next = attachments
                .last()
                .map(|attachment| PickerCursor::Attachments(attachment.file.id.clone()));
            for attachment in attachments {
                if attachment.project_directory_id != project || attachment.file.id.is_empty() {
                    return Err(ClientError::InvalidResponse);
                }
                // chat_id is upload provenance, not an authorization boundary.
                // The scoped Saved API authorizes principal + project; runtime
                // admission reauthorizes each ID. Never invent a cross-chat claim.
                let available = !attachment.retired;
                let detail = if attachment.retired {
                    "Retired; cannot attach".to_owned()
                } else {
                    format!(
                        "{} · {} bytes · {}{}",
                        attachment.file.content_type,
                        attachment.file.size,
                        attachment.file.id,
                        attachment
                            .chat_id
                            .map_or(String::new(), |id| format!(" · uploaded in chat {id}"))
                    )
                };
                rows.push(Choice::new(
                    &attachment.file.name,
                    detail,
                    available.then_some(PaletteAction::Attach(attachment.clone())),
                ));
            }
            rows
        }
        (PickerScope::Bots, PickerData::SidebarBots(bots, chats, cursor)) if context.navigation => {
            next = cursor.map(PickerCursor::Chats);
            use kanto_frontend_shared::presentation::row_status::{waiting_first, RowStatus};
            let solo_chats: std::collections::HashMap<_, _> = chats
                .iter()
                .filter_map(|chat| chat.solo_bot.as_deref().map(|bot| (bot, chat)))
                .collect();
            let mut rows = Vec::new();
            for bot in bots {
                let latest = solo_chats.get(bot.id.as_str()).copied();
                rows.push((
                    latest.map_or(RowStatus::Idle, |chat| chat.status),
                    Choice::new(
                        bot.name,
                        latest.map_or(String::new(), bot_chat_detail),
                        (!bot.id.is_empty()).then_some(PaletteAction::OpenBot(bot.id)),
                    ),
                ));
            }
            rows.extend(
                chats
                    .into_iter()
                    .filter(|chat| chat.solo_bot.is_none())
                    .map(|chat| {
                        let detail = bot_chat_detail(&chat);
                        (
                            chat.status,
                            Choice::new(
                                chat.chat.title,
                                detail,
                                Some(PaletteAction::Intent(UiIntent::OpenChat(chat.chat.id))),
                            ),
                        )
                    }),
            );
            waiting_first(&mut rows, |(status, _)| *status);
            rows.into_iter().map(|(_, choice)| choice).collect()
        }
        (PickerScope::Bots, PickerData::Bots(bots)) => bots
            .into_iter()
            .map(|bot| {
                Choice::new(
                    bot.name,
                    if context.navigation {
                        String::new()
                    } else {
                        format!(
                            "{} · {}/{} · {}",
                            bot.agent_id,
                            bot.provider,
                            bot.model,
                            bot.engine.label()
                        )
                    },
                    (!bot.id.is_empty()).then_some(PaletteAction::OpenBot(bot.id)),
                )
            })
            .collect(),
        _ => return Err(ClientError::InvalidResponse),
    };
    Ok((choices, next))
}

pub(super) fn account_reason(account: &ProviderAccountView) -> Option<&str> {
    if account.claim_required {
        Some("Claim account")
    } else if !account.enabled {
        Some("Account is disabled")
    } else if !account.credential_present {
        Some("Connect this account before selecting a model")
    } else {
        account.connection_message.as_deref()
    }
}
fn model_choices(mut data: ModelData) -> Vec<Choice> {
    data.accounts.sort_by(|a, b| {
        (&a.account.provider_id, &a.account.label, &a.account.id).cmp(&(
            &b.account.provider_id,
            &b.account.label,
            &b.account.id,
        ))
    });
    let mut rows = Vec::new();
    for AccountModels { account, catalog } in data.accounts {
        let first = rows.len();
        let provider = account.provider_id.clone();
        let provider_name = kanto_contracts::providers::inventory::find_provider(&provider)
            .map_or("", |provider| provider.label);
        let group = if provider_name.is_empty() {
            account.label.clone()
        } else {
            format!("{provider_name} · {}", account.label)
        };
        let catalog = match catalog {
            Ok(catalog) => catalog,
            Err(_) => {
                if let Some(reason) = account_reason(&account) {
                    let mut row = Choice::new(&account.label, reason, None);
                    row.group = provider_name.into();
                    row.provider = Some(provider);
                    rows.push(row);
                }
                continue;
            }
        };
        for model in catalog
            .models
            .into_iter()
            .filter(|model| model.is_conversation())
        {
            // No prompt/name regex. Non-text/decision/media-only models are not
            // conversation choices. Unknown modalities are explicitly unavailable.
            if model
                .capabilities
                .output_modalities
                .value()
                .is_some_and(|m| !m.iter().any(|m| m == "text"))
            {
                continue;
            }
            let lifecycle = model.capabilities.lifecycle_status.value();
            let reason = account_reason(&account).or_else(|| {
                if lifecycle.is_some_and(|status| !status.is_selectable()) {
                    Some("Model is not selectable")
                } else if model.capabilities.output_modalities.value().is_none() {
                    Some("Can't tell if this model supports chat")
                } else {
                    None
                }
            });
            let pin = ModelPin {
                provider_id: account.provider_id.clone(),
                account_id: account.id.clone(),
                model_id: model.id.clone(),
                catalog_revision: catalog.revision,
                protocol: model.protocol,
            };
            let effort = model
                .capabilities
                .reasoning
                .value()
                .filter(|r| r.supported && r.wire_format.value().is_some())
                .map(|r| {
                    r.variants
                        .iter()
                        .filter(|effort| **effort != ThinkingVariant::Default)
                        .map(|effort| effort.label())
                        .collect::<Vec<_>>()
                        .join("/")
                });
            let detail = format!(
                "{group}{}{}{}",
                effort
                    .as_ref()
                    .filter(|e| !e.is_empty())
                    .map_or(String::new(), |e| format!(" · {e}")),
                model
                    .selection_notice
                    .as_ref()
                    .map_or(String::new(), |notice| format!(" · {notice}")),
                reason.map_or(String::new(), |reason| format!(" · {reason}"))
            );
            let label = if model.label == pin.model_id {
                model.label.rsplit('/').next().unwrap_or(&model.label)
            } else {
                &model.label
            };
            let mut row = Choice::new(
                label,
                detail,
                reason.is_none().then_some(PaletteAction::SelectModel(pin)),
            );
            row.group = if provider_name.is_empty() {
                account.label.clone()
            } else {
                provider_name.into()
            };
            if let Some(window) = model.capabilities.context_window.value() {
                // Model catalog numbers are token counts.
                row.trailing = format!("{} ctx", crate::tui::views::shell::tokens(*window));
            }
            rows.push(row);
        }
        for row in &mut rows[first..] {
            row.provider = Some(provider.clone());
        }
    }
    rows
}

#[derive(Clone)]
pub(super) enum EffortUnavailable {
    NoModel,
    Account(String),
}

impl EffortUnavailable {
    pub(super) fn message(&self) -> &str {
        match self {
            Self::NoModel => "Choose a model before choosing effort.",
            Self::Account(reason) => reason,
        }
    }
}

fn effort_choices(pin: ModelPin, data: AccountModels) -> Result<Vec<Choice>, ClientError> {
    if data.account.provider_id != pin.provider_id || data.account.id != pin.account_id {
        return Err(ClientError::InvalidResponse);
    }
    if account_reason(&data.account).is_some() {
        return Ok(Vec::new());
    }
    let catalog = data.catalog?;
    if pin.catalog_revision != catalog.revision {
        return Err(ClientError::Conflict);
    }
    let model = catalog
        .models
        .iter()
        .find(|model| model.id == pin.model_id)
        .ok_or(ClientError::Conflict)?;
    if model
        .capabilities
        .output_modalities
        .value()
        .is_none_or(|m| !m.iter().any(|m| m == "text"))
        || model
            .capabilities
            .lifecycle_status
            .value()
            .is_some_and(|s| !s.is_selectable())
    {
        return Ok(Vec::new());
    }
    let Some(reasoning) = model
        .capabilities
        .reasoning
        .value()
        .filter(|r| r.supported && r.wire_format.value().is_some())
    else {
        return Ok(Vec::new());
    };
    Ok(reasoning
        .variants
        .iter()
        .filter_map(|effort| {
            // Default means inheritance, not a known numeric/provider default. Never
            // turn it into a saved override when the user is choosing explicit effort.
            if *effort == ThinkingVariant::Default {
                return None;
            }
            Some(Choice::new(
                effort.label(),
                &model.label,
                Some(PaletteAction::SelectEffort {
                    model: pin.clone(),
                    effort: *effort,
                }),
            ))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::machines::{RemoteServerProfile, SavedMachine};

    fn saved(id: &str, label: &str) -> SavedMachine {
        SavedMachine {
            profile: RemoteServerProfile {
                id: id.into(),
                label: label.into(),
                endpoint_id: format!("endpoint-{id}"),
                endpoint_fingerprint: "endpoint…".into(),
                device_id: format!("device-{id}"),
                user_id: "owner".into(),
                role: "admin".into(),
            },
            is_default: false,
        }
    }

    fn rows(context: &PickerContext, machines: Vec<SavedMachine>) -> Vec<(String, String)> {
        machine_rows(context, machines)
            .into_iter()
            .map(|choice| (choice.label, choice.detail))
            .collect()
    }

    #[test]
    fn machine_rows_keep_labels_through_failure_and_recovery() {
        let context = PickerContext {
            machine: Some("srv_a".into()),
            unreachable: vec![Some("srv_a".into()), Some("srv_c".into())],
            open_elsewhere: vec![None],
            ..Default::default()
        };
        let machines = || {
            vec![
                saved("srv_a", "Build box"),
                saved("srv_b", "Laptop"),
                saved("srv_c", "Phone"),
            ]
        };
        assert_eq!(
            rows(&context, machines()),
            [
                (
                    "This computer",
                    "Where this terminal runs · drafts or running work open"
                ),
                ("Build box", "Paired machine · current"),
                ("Laptop", "Paired machine"),
                ("Phone", "Paired machine"),
            ]
            .map(|(label, detail)| (label.to_owned(), detail.to_owned()))
        );
        let failed = rows(&context, machines());
        let mut recovered = context.clone();
        recovered.unreachable.clear();
        assert_eq!(failed, rows(&recovered, machines()));
        let choices = machine_rows(&PickerContext::default(), Vec::new());
        assert_eq!(choices[0].detail, "Where this terminal runs · current");
        assert_eq!(choices[1].label, "No paired machines");
        assert!(choices[1].action.is_none());
    }
}
