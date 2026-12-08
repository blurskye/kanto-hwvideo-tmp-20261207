//! Read-only typed client adapters. Invoked by input/root tasks, never rendering.
use super::{AccountModels, ModelData, ModelPin, PickerData, PickerTicket};
use kanto_client::{
    attachments::AttachmentConnection,
    bots::BotConnection,
    connection::ClientError,
    conversations::ConversationConnection,
    projects::ProjectConnection,
    providers::{ProviderAccountsConnection, ProviderCatalogConnection},
};
use kanto_contracts::conversations::browse::{ChatCursor, ChatPageRequest};

pub(crate) enum PickerQuery {
    Chats(ChatPageRequest),
    Projects,
    ProjectRecords,
    Models {
        provider_ids: Vec<String>,
    },
    Agents,
    Effort(ModelPin),
    Attachments {
        project: String,
        after: Option<String>,
    },
    Bots,
    SidebarBots(Option<ChatCursor>),
}
pub(crate) struct PickerRequest {
    pub ticket: PickerTicket,
    pub query: PickerQuery,
}
pub(crate) struct PickerReply {
    pub ticket: PickerTicket,
    pub result: Result<PickerData, ClientError>,
}
impl PickerRequest {
    pub(crate) async fn load(self) -> PickerReply {
        let connection = self.ticket.owner.session.connection();
        let result = match self.query {
            PickerQuery::Chats(request) => {
                connection.chat_page(request).await.map(PickerData::Chats)
            }
            PickerQuery::Projects => connection.projects().await.map(PickerData::Projects),
            PickerQuery::ProjectRecords => connection
                .list_projects()
                .await
                .map(PickerData::ProjectRecords),
            PickerQuery::Agents => connection.list_agents().await.map(PickerData::Agents),
            PickerQuery::Attachments { project, after } => {
                if self.ticket.project.as_deref() != Some(project.as_str()) {
                    Err(ClientError::InvalidRequest)
                } else {
                    connection
                        .attachments_page(project, after)
                        .await
                        .map(PickerData::Attachments)
                }
            }
            PickerQuery::Bots => connection.bots().await.map(PickerData::Bots),
            PickerQuery::SidebarBots(after) => {
                crate::tui::sidebar::bot_catalog(&self.ticket.owner.session, after).await
            }
            PickerQuery::Effort(pin) => {
                // Exact account; no fallback to another account/model if removed.
                let result = async {
                    let accounts = connection
                        .list_provider_accounts(pin.provider_id.clone())
                        .await?;
                    let account = accounts
                        .into_iter()
                        .find(|a| a.id == pin.account_id && a.provider_id == pin.provider_id)
                        .ok_or(ClientError::Conflict)?;
                    let catalog = if !account.is_ready() {
                        Err(ClientError::Forbidden)
                    } else {
                        connection
                            .list_provider_models(pin.provider_id.clone(), pin.account_id.clone())
                            .await
                    };
                    Ok(PickerData::Effort {
                        pin,
                        data: AccountModels { account, catalog },
                    })
                }
                .await;
                result
            }
            PickerQuery::Models { provider_ids } => {
                if provider_ids.len() > 64 || provider_ids.iter().any(|id| id.is_empty()) {
                    Err(ClientError::InvalidRequest)
                } else {
                    let mut data = ModelData::default();
                    let mut seen = Vec::new();
                    for provider in provider_ids {
                        if seen.contains(&provider) {
                            continue;
                        }
                        seen.push(provider.clone());
                        let accounts =
                            match connection.list_provider_accounts(provider.clone()).await {
                                Ok(accounts) => accounts,
                                Err(error) => {
                                    data.errors.push((provider, error));
                                    continue;
                                }
                            };
                        if accounts.len() > 128
                            || accounts.iter().any(|account| {
                                account.provider_id != provider || account.id.is_empty()
                            })
                        {
                            data.errors.push((provider, ClientError::InvalidResponse));
                            continue;
                        }
                        let mut account_ids = Vec::new();
                        for account in accounts {
                            if account_ids.contains(&account.id) {
                                data.errors
                                    .push((provider.clone(), ClientError::InvalidResponse));
                                continue;
                            }
                            account_ids.push(account.id.clone());
                            // Do not provoke provider discovery with a disabled,
                            // unclaimed or unconnected account. Keep it explicit.
                            let catalog = if !account.is_ready() {
                                Err(ClientError::Forbidden)
                            } else {
                                connection
                                    .list_provider_models(provider.clone(), account.id.clone())
                                    .await
                            };
                            data.accounts.push(AccountModels { account, catalog });
                        }
                    }
                    Ok(PickerData::Models(data))
                }
            }
        };
        // Even errors retain the originating epoch. Palette checks it against the
        // actual selected session on receipt, not against this captured clone.
        PickerReply {
            ticket: self.ticket,
            result,
        }
    }
}
