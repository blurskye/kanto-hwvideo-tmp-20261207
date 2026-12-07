//! Bot roster and saved identity, through the same client calls as the web.
use crate::{
    api::{
        BotBelongingsView, BotChangeInfo, BotEngine, BotGrant, BotInfo, BotPoolChoice, BotProjects,
        BotSecretGrant, BotStartedChatRow, BotStartedChatsPage, BotVmImage, LatestWords,
        ProjectChoice,
    },
    composer::{effort_key, parse_effort},
    machines::{self, describe},
};
use futures_util::{stream, StreamExt};
use kanto_client::{
    bots::BotConnection, configuration::ConfigurationConnection, connection::ClientError,
    conversations::ConversationConnection, iroh::IrohConnection,
    machines_client::profile::validate_saved_avatar, projects::ProjectConnection,
    providers::pools::PoolsConnection,
};
use kanto_contracts::bots::{
    self as contract, Bot, BotChange, BotChangeTarget, BotProjectDeletion, BotScope, EngineConfig,
    NewBot, ProjectGrant, SecretGrant, UpdateBot,
};
use kanto_contracts::conversations::transcript::{TranscriptEntry, TranscriptRequest, PAGE_SIZE};

use kanto_contracts::providers::{
    pools::{ListPools, ModelSelection},
    ThinkingVariant,
};

pub(crate) async fn pool_choices(machine_id: String) -> Result<Vec<BotPoolChoice>, String> {
    let connection = machines::connection(&machine_id)?;
    let mut choices = Vec::new();
    let mut after = None;
    loop {
        let page = connection
            .list_pools(ListPools { after, limit: 100 })
            .await
            .map_err(describe)?;
        for pool in page.pools {
            for alias in pool.configuration.aliases {
                let Some(alias_id) = alias.id else { continue };
                choices.push(BotPoolChoice {
                    selection: ModelSelection::PoolAlias {
                        pool_id: pool.id.clone(),
                        alias_id,
                        revision: pool.revision,
                    }
                    .into(),
                    label: format!("{} · {}", pool.configuration.label, alias.label),
                    available: !pool.retired
                        && !pool.configuration.paused
                        && alias.targets.iter().any(|target| target.enabled),
                });
            }
        }
        after = page.next_after;
        if after.is_none() {
            return Ok(choices);
        }
    }
}

fn info(mut bot: Bot) -> BotInfo {
    if bot.icon.starts_with("data:") && validate_saved_avatar(&bot.icon).is_err() {
        bot.icon.clear();
    }
    let thinking = ThinkingVariant::from_label(&bot.thinking_variant);
    let effort = if thinking.label() == bot.thinking_variant {
        effort_key(thinking).to_owned()
    } else {
        bot.thinking_variant
    };
    BotInfo {
        id: bot.id,
        name: bot.name,
        icon: bot.icon,
        avatar_seed: bot.avatar_seed,
        instructions: bot.instructions,
        agent_id: bot.agent_id,
        model_selection: bot.model_selection.map(Into::into),
        provider: bot.provider,
        model: bot.model,
        effort,
        tag: bot.tag.unwrap_or_default(),
        browser: bot.browser,
        engine: engine_info(bot.engine),
        notifications: None,
        ask_first: bot.ask_first.iter().map(BotScope::key).collect(),
        secrets: bot
            .secrets
            .into_iter()
            .map(|grant| BotSecretGrant { id: grant.id })
            .collect(),
        projects: bot.projects.into(),
        revision: bot.revision,
    }
}

fn engine_info(engine: EngineConfig) -> BotEngine {
    match engine {
        EngineConfig::Host => BotEngine::Host,
        EngineConfig::Sandbox { network } => BotEngine::Sandbox { network },
        EngineConfig::Container { network, desktop } => BotEngine::Container {
            image: "docker.io/library/debian:stable".into(),
            network,
            desktop,
        },
        EngineConfig::VirtualMachine {} => BotEngine::VirtualMachine {
            image: BotVmImage::Debian,
            cpus: 2,
            memory_mb: 4096,
        },
    }
}

fn engine_config(engine: BotEngine) -> Result<EngineConfig, String> {
    Ok(match engine {
        BotEngine::Host => EngineConfig::Host,
        BotEngine::Sandbox { network } => EngineConfig::Sandbox { network },
        BotEngine::Container {
            network, desktop, ..
        } => EngineConfig::Container { network, desktop },
        BotEngine::VirtualMachine { .. } => EngineConfig::VirtualMachine {},
        BotEngine::Remote { .. } => return Err("Choose a supported engine.".into()),
    })
}

/// Registered project directories, the ids bot grants name.
pub(crate) async fn project_choices(machine_id: String) -> Result<Vec<ProjectChoice>, String> {
    let connection = machines::connection(&machine_id)?;
    let (directories, saved) =
        futures_util::join!(connection.projects(), connection.list_projects());
    let saved = saved.map_err(describe)?;
    Ok(directories
        .map_err(describe)?
        .into_iter()
        .map(|directory| ProjectChoice {
            made_by: saved
                .iter()
                .find(|project| Some(project.id) == directory.record_id)
                .and_then(|project| project.made_by.clone()),
            value: directory.id.clone(),
            label: directory.label,
            project_id: directory.record_id,
            directory_id: Some(directory.id),
            path: Some(directory.path),
        })
        .collect())
}

impl From<contract::BotProjects> for BotProjects {
    fn from(projects: contract::BotProjects) -> Self {
        Self {
            rows: projects
                .rows
                .into_iter()
                .map(|grant| BotGrant {
                    project_id: grant.project_id,
                })
                .collect(),
            any_project: projects.any_project,
        }
    }
}

impl From<BotProjects> for contract::BotProjects {
    fn from(projects: BotProjects) -> Self {
        Self {
            rows: projects
                .rows
                .into_iter()
                .map(|grant| ProjectGrant::new(grant.project_id))
                .collect(),
            any_project: projects.any_project,
        }
    }
}

pub(crate) async fn list(machine_id: String) -> Result<Vec<BotInfo>, String> {
    let connection = machines::connection(&machine_id)?;
    Ok(connection
        .bots()
        .await
        .map_err(describe)?
        .into_iter()
        .map(info)
        .collect())
}

fn draft(bot: BotInfo) -> Result<NewBot, String> {
    let engine = engine_config(bot.engine)?;
    let thinking_variant = if bot.effort.is_empty() {
        String::new()
    } else {
        parse_effort(&bot.effort)
            .map_err(|_| "Choose a reasoning level.")?
            .label()
            .to_owned()
    };
    Ok(NewBot {
        name: bot.name,
        icon: bot.icon,
        avatar_seed: bot.avatar_seed,
        instructions: bot.instructions,
        agent_id: bot.agent_id,
        model_selection: bot.model_selection.map(Into::into),
        provider: bot.provider,
        model: bot.model,
        thinking_variant,
        engine,
        secrets: bot
            .secrets
            .into_iter()
            .map(|grant| SecretGrant { id: grant.id })
            .collect(),
        tag: Some(bot.tag.trim().to_owned()).filter(|tag| !tag.is_empty()),
        browser: bot.browser,
        ask_first: bot
            .ask_first
            .iter()
            .map(|key| BotScope::from_key(key).ok_or_else(|| "Couldn't save the bot.".to_owned()))
            .collect::<Result<Vec<_>, _>>()
            .map(|scopes| contract::kept_asks(&scopes))?,
        projects: bot.projects.into(),
        ..NewBot::default()
    })
}

pub(crate) async fn save(machine_id: String, bot: BotInfo) -> Result<bool, String> {
    let connection = machines::connection(&machine_id)?;
    let (id, revision) = (bot.id.clone(), bot.revision);
    let mut draft = draft(bot)?;
    let saved = if id.is_empty() {
        connection.create_bot(draft).await
    } else {
        // The phone does not edit these fields. Carry them forward only from
        // the same revision; update_bot still checks it atomically on save.
        let Some(current) = connection
            .bots()
            .await
            .map_err(describe)?
            .into_iter()
            .find(|current| current.id == id && current.revision == revision)
        else {
            return Ok(false);
        };
        draft.memory = Some(current.memory);
        connection
            .update_bot(UpdateBot {
                id,
                expected_revision: revision,
                draft,
            })
            .await
    };
    match saved {
        Ok(_) => Ok(true),
        Err(ClientError::Conflict) => Ok(false),
        Err(error) => Err(describe(error)),
    }
}
pub(crate) async fn delete(machine_id: String, id: String) -> Result<(), String> {
    machines::connection(&machine_id)?
        .delete_bot(id)
        .await
        .map_err(describe)
}

pub(crate) async fn hook_count(machine_id: String, id: String) -> Result<i64, String> {
    let count = machines::connection(&machine_id)?
        .bot_hook_count(id)
        .await
        .map_err(describe)?;
    Ok(i64::try_from(count).unwrap_or(i64::MAX))
}

pub(crate) async fn bot_made_projects(
    machine_id: String,
    id: String,
) -> Result<Vec<String>, String> {
    machines::connection(&machine_id)?
        .bot_made_projects(id)
        .await
        .map_err(describe)
}

pub(crate) async fn belongings(
    machine_id: String,
    id: String,
) -> Result<BotBelongingsView, String> {
    let belongings = machines::connection(&machine_id)?
        .bot_belongings(id)
        .await
        .map_err(describe)?;
    let count = |value: u64| u32::try_from(value).unwrap_or(u32::MAX);
    Ok(BotBelongingsView {
        schedules: count(belongings.schedules),
        channels: count(belongings.channels),
        secrets: count(belongings.secrets),
        projects: count(belongings.projects),
    })
}

pub(crate) async fn delete_with_projects(
    machine_id: String,
    id: String,
    delete_projects: bool,
) -> Result<(), String> {
    let projects = if delete_projects {
        BotProjectDeletion::DeleteProjects
    } else {
        BotProjectDeletion::KeepProjects
    };
    machines::connection(&machine_id)?
        .delete_bot_with_projects(id, projects)
        .await
        .map_err(describe)
}

pub(crate) async fn started_chats(
    machine_id: String,
    id: String,
    before: Option<i64>,
) -> Result<BotStartedChatsPage, String> {
    let page = machines::connection(&machine_id)?
        .bot_started_chats(id, before)
        .await
        .map_err(describe)?;
    Ok(started_chats_page(page))
}

fn started_chats_page(page: contract::BotStartedChats) -> BotStartedChatsPage {
    BotStartedChatsPage {
        chats: page
            .chats
            .into_iter()
            .map(|chat| BotStartedChatRow {
                updated_at: kanto_frontend_shared::presentation::relative_time::parse_timestamp(
                    &chat.updated_at,
                ),
                chat_id: chat.chat_id,
                title: chat.title,
                project_id: chat.project_id,
            })
            .collect(),
        next_before: page.next_before,
    }
}

/// Transcript pages read at once while gathering bot rows.
const LATEST_CONCURRENCY: usize = 6;

pub(crate) async fn latest(
    machine_id: String,
    group_chats: Vec<i64>,
) -> Result<Vec<LatestWords>, String> {
    let connection = machines::connection(&machine_id)?;
    let bots = connection.bots().await.map_err(describe)?;
    let groups = group_chats.into_iter().map(|id| (None, id));
    let connection = &connection;
    let owned: Vec<(Option<String>, i64)> = stream::iter(bots)
        .map(|bot| async move {
            let chat_id = connection.bot_thread(bot.id.clone()).await.ok().flatten()?;
            Some((Some(bot.id), chat_id))
        })
        .buffered(LATEST_CONCURRENCY)
        .filter_map(|row| async move { row })
        .collect()
        .await;
    Ok(stream::iter(owned.into_iter().chain(groups))
        .map(|(bot_id, chat_id)| async move {
            LatestWords {
                chat_id,
                bot_id,
                preview: words(connection, chat_id).await,
            }
        })
        .buffered(LATEST_CONCURRENCY)
        .collect()
        .await)
}

/// The last thing said in a chat; empty when it cannot be read.
async fn words(connection: &IrohConnection, chat_id: i64) -> String {
    connection
        .transcript_page(TranscriptRequest {
            chat_id,
            before: None,
            through: i64::MAX,
            limit: PAGE_SIZE,
        })
        .await
        .map(|page| last_words(&page.entries))
        .unwrap_or_default()
}

/// One line of plain text: markdown marks dropped, whitespace collapsed.
fn one_line(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, '#' | '*' | '_' | '`' | '>' | '[' | ']'))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The newest message you or a bot wrote, ignoring tools, thinking and errors.
fn last_words(entries: &[TranscriptEntry]) -> String {
    entries
        .iter()
        .rev()
        .map(|entry| &entry.message)
        .filter(|message| matches!(message.role.as_str(), "user" | "assistant"))
        .map(|message| one_line(&message.content))
        .find(|text| !text.is_empty())
        .unwrap_or_default()
}

fn change_info(change: BotChange) -> BotChangeInfo {
    BotChangeInfo {
        bot_id: change.bot_id,
        project_id: change.project_id,
        path: change.path,
        branch: change.branch,
        files: change.files,
        added: change.added,
        removed: change.removed,
        paths: change.paths,
        comparison_unavailable: change.comparison_unavailable,
        chat_id: change.chat_id,
        updated_at: change.updated_at,
        scan_fault: change.scan_fault,
    }
}
pub(crate) async fn changes(machine_id: String) -> Result<Vec<BotChangeInfo>, String> {
    Ok(machines::connection(&machine_id)?
        .bot_changes()
        .await
        .map_err(describe)?
        .into_iter()
        .map(change_info)
        .collect())
}
pub(crate) async fn discard_changes(
    machine_id: String,
    bot_id: String,
    project_id: String,
    expected_revision: String,
) -> Result<(), String> {
    machines::connection(&machine_id)?
        .discard_bot_changes(
            BotChangeTarget { bot_id, project_id },
            Some(expected_revision),
        )
        .await
        .map_err(describe)
}
pub(crate) async fn merge_changes(
    machine_id: String,
    bot_id: String,
    project_id: String,
) -> Result<String, String> {
    machines::connection(&machine_id)?
        .merge_bot_changes(BotChangeTarget { bot_id, project_id })
        .await
        .map(|outcome| outcome.into_message())
        .map_err(describe)
}

pub(crate) async fn add_to_chat(
    machine_id: String,
    chat_id: i64,
    bot_id: String,
) -> Result<Vec<String>, String> {
    machines::connection(&machine_id)?
        .add_chat_bot(chat_id, bot_id)
        .await
        .map_err(describe)
}
pub(crate) async fn remove_from_chat(
    machine_id: String,
    chat_id: i64,
    bot_id: String,
) -> Result<Vec<String>, String> {
    machines::connection(&machine_id)?
        .remove_chat_bot(chat_id, bot_id)
        .await
        .map_err(describe)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::conversations::transcript::TranscriptMessage;

    fn bot(engine: BotEngine, projects: BotProjects) -> BotInfo {
        BotInfo {
            id: String::new(),
            name: "Researcher".into(),
            icon: String::new(),
            avatar_seed: "abc12345".into(),
            instructions: String::new(),
            agent_id: "build".into(),
            model_selection: None,
            provider: String::new(),
            model: String::new(),
            effort: String::new(),
            tag: " Support ".into(),
            browser: true,
            engine,
            notifications: Some("all".into()),
            ask_first: vec!["commands".into()],
            secrets: vec![BotSecretGrant {
                id: "deploy-key".into(),
            }],
            projects,
            revision: 0,
        }
    }

    #[test]
    fn bot_info_keeps_valid_pictures_and_drops_oversized_ones() {
        const VALID: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAYAAADED76LAAAAEklEQVR4nGOQ2+f2Hx9mGBkKAADCiEH62MCDAAAAAElFTkSuQmCC";
        // A 256x256 PNG fits the encoded byte budget but exceeds the saved avatar edge.
        const OVERSIZED: &str = concat!(
            "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAQAAAAEACAAAAAB5Gfe6AAAAVElEQVR4nO3BAQEAAACAkP6v7ggK",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAGAEPAAFN9soGAAAAAElFTkSuQmCC",
        );
        for (icon, expected) in [(VALID, VALID), (OVERSIZED, ""), ("agent", "agent")] {
            let bot = Bot {
                id: "bot".into(),
                name: "Teammate".into(),
                icon: icon.into(),
                avatar_seed: String::new(),
                instructions: String::new(),
                agent_id: "agent".into(),
                model_selection: None,
                provider: String::new(),
                model: String::new(),
                thinking_variant: String::new(),
                engine: Default::default(),
                secrets: Vec::new(),

                memory: kanto_contracts::memory::MemoryLayers::bot_default(),
                ask_first: Vec::new(),
                tag: None,
                browser: false,
                projects: Default::default(),
                revision: 1,
                created_at: 1,
            };
            assert_eq!(info(bot).icon, expected);
        }
    }

    #[test]
    fn started_chats_keep_their_order_cursor_and_time() {
        let page = started_chats_page(contract::BotStartedChats {
            chats: vec![
                contract::BotStartedChat {
                    chat_id: 9,
                    title: "Morning check-in".into(),
                    project_id: Some(2),
                    updated_at: "2026-11-21T00:00:00Z".into(),
                    running_since: None,
                    queued: false,
                },
                contract::BotStartedChat {
                    chat_id: 4,
                    title: "Old".into(),
                    project_id: None,
                    updated_at: "not a time".into(),
                    running_since: None,
                    queued: false,
                },
            ],
            next_before: Some(4),
        });
        assert_eq!(page.next_before, Some(4));
        assert_eq!(
            page.chats
                .iter()
                .map(|chat| (chat.chat_id, chat.project_id, chat.updated_at.is_some()))
                .collect::<Vec<_>>(),
            vec![(9, Some(2), true), (4, None, false)]
        );
    }

    fn projects(any_project: bool) -> BotProjects {
        BotProjects {
            rows: Vec::new(),
            any_project,
        }
    }

    #[test]
    fn grants_keep_ids_and_any_project_both_ways() {
        let saved = contract::BotProjects {
            rows: vec![ProjectGrant::new("lab".into())],
            any_project: true,
        };
        let view = BotProjects::from(saved.clone());
        assert_eq!(
            view.rows,
            [BotGrant {
                project_id: "lab".into()
            }]
        );
        assert!(view.any_project);
        assert_eq!(contract::BotProjects::from(view), saved);
    }

    #[test]
    fn a_draft_saves_the_tag_browser_and_desktop_the_page_shows() {
        let saved = draft(bot(
            BotEngine::Container {
                image: " debian:stable ".into(),
                network: true,
                desktop: false,
            },
            projects(false),
        ))
        .unwrap();
        assert_eq!(saved.tag.as_deref(), Some("Support"));
        assert!(saved.browser);
        assert_eq!(
            saved.engine,
            EngineConfig::Container {
                network: true,
                desktop: false,
            }
        );
        let mut blank = bot(BotEngine::Host, projects(false));
        blank.tag = "  ".into();
        assert_eq!(draft(blank).unwrap().tag, None);
    }

    #[test]
    fn a_bot_draft_distinguishes_an_exact_pool_from_agent_inheritance() {
        let selected = ModelSelection::PoolAlias {
            pool_id: "pool".into(),
            alias_id: "alias".into(),
            revision: 4,
        };
        for selection in [Some(selected), None] {
            let mut view = bot(BotEngine::Host, projects(true));
            view.model_selection = selection.clone().map(Into::into);
            let saved = draft(view).unwrap();
            assert_eq!(saved.model_selection, selection);
            assert!(saved.provider.is_empty() && saved.model.is_empty());
        }
    }

    #[test]
    fn a_saved_draft_keeps_the_engine_grants_secrets_and_asks() {
        let draft = draft(bot(
            BotEngine::Sandbox { network: true },
            BotProjects {
                rows: vec![BotGrant {
                    project_id: "d1".into(),
                }],
                any_project: false,
            },
        ))
        .unwrap();
        assert_eq!(draft.ask_first, [BotScope::Commands]);
        assert_eq!(draft.engine, EngineConfig::Sandbox { network: true });
        assert_eq!(
            draft.projects,
            contract::BotProjects::chosen(vec![ProjectGrant::new("d1".into())])
        );
        assert_eq!(
            draft.secrets,
            [SecretGrant {
                id: "deploy-key".into()
            }]
        );
    }

    #[test]
    fn an_unreadable_ask_first_scope_refuses_the_bot_save() {
        let mut input = bot(BotEngine::Host, projects(true));
        input.ask_first.push("unrecognized".into());
        assert_eq!(draft(input).unwrap_err(), "Couldn't save the bot.");
    }

    #[test]
    fn removed_engine_fields_do_not_reach_the_backend() {
        let vm = BotEngine::VirtualMachine {
            image: BotVmImage::File {
                path: "~/old".into(),
            },
            cpus: 7,
            memory_mb: 12345,
        };
        assert_eq!(
            draft(bot(vm, projects(true))).unwrap().engine,
            EngineConfig::VirtualMachine {}
        );
        let remote = BotEngine::Remote {
            host: "old".into(),
            port: 22,
            user: "owner".into(),
            key_secret: "saved".into(),
        };
        assert_eq!(
            draft(bot(remote, projects(false))).unwrap_err(),
            "Choose a supported engine."
        );
    }

    fn entry(role: &str, content: &str) -> TranscriptEntry {
        TranscriptEntry {
            signed_out: None,
            message: TranscriptMessage {
                created_at: None,
                reminder_prompt_names: Vec::new(),
                sender: None,
                steered: false,
                bot_id: None,
                attachments: Vec::new(),
                id: 1,
                chat_id: 1,
                role: role.to_owned(),
                content: content.to_owned(),
                tool_name: None,
                tool_title: None,
                tool_target: None,
                tool_success: None,
                tool_presentation_json: None,
            },
            content_chars: content.chars().count() as u64,
            tool_call_id: None,
            presentation_deferred: false,
            usage_limit: None,
            failed_run: None,
        }
    }

    #[test]
    fn a_bot_row_shows_the_last_thing_said_on_one_line() {
        let entries = [
            entry("user", "Check the **tests**"),
            entry(
                "assistant",
                "## Done\n\nThree checks   now run `before` anything.",
            ),
            entry("tool", "ls -la"),
            entry("assistant", "  "),
        ];
        assert_eq!(
            last_words(&entries),
            "Done Three checks now run before anything."
        );
        assert_eq!(last_words(&entries[2..]), "");
    }
}
