//! Owns each user's saved bots and the binding between a bot and its chats.
//! `create`, `update`, `list` and `delete` manage bots, while `set_chat_bot` and
//! `resolve_for_run` keep a chat tied to its original bot.
//! It does not execute the bot's agent; `runs` handles execution and
//! `storage::db::queries::bots` handles database queries.
use crate::{
    identity::Principal,
    projects::Projects,
    runs::admission::{valid_model_id, valid_selection_id, validate_model_selection},
    storage::db::{queries::bots as bot_queries, Database},
};
use anyhow::{ensure, Result};
use kanto_contracts::bots::{
    kept_asks, Bot, BotBelongings, BotCursor, BotPage, BotProjects, EngineConfig, NewBot, UpdateBot,
};

pub mod changes;

pub mod chat_bots;
pub(crate) mod copies;
pub mod grants;
pub mod project_tools;
pub(crate) mod requests;
mod routing;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateError {
    Conflict,
    NotFound,
    InvalidRevision,
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Conflict => "This bot changed since you opened it. Your edits are kept; reload the saved bot before editing again.",
            Self::NotFound => "That bot no longer exists.",
            Self::InvalidRevision => "A bot update needs a valid saved revision.",
        })
    }
}
impl std::error::Error for UpdateError {}

// Leave room for saved fields and JSON framing under the client's 4 MiB limit.
const MAX_BOT_DRAFT_BYTES: usize = 3 * 1024 * 1024;
const MAX_BOT_PAGE_BYTES: usize = 4 * 1024 * 1024 - 1024;
const BOT_PAGE_SIZE: usize = 8;

fn normalize(new: &NewBot) -> Result<NewBot> {
    let name = new.name.trim().chars().take(64).collect::<String>();
    ensure!(!name.is_empty(), "A bot needs a name.");
    let icon = new.icon.trim();
    let icon = if icon.starts_with("data:") {
        kanto_platform::avatar::validate_saved(icon)?;
        icon.to_owned()
    } else {
        String::new()
    };
    ensure!(
        new.instructions.len() <= 16 * 1024,
        "Bot instructions exceed 16 KiB."
    );
    let agent_id = new.agent_id.trim();
    ensure!(
        agent_id.is_empty() || valid_selection_id(agent_id),
        "Choose the agent that powers this bot."
    );
    let provider = new.provider.trim();
    let model = new.model.trim();
    let thinking_variant = new.thinking_variant.trim();
    ensure!(
        [provider, thinking_variant]
            .into_iter()
            .all(|id| id.is_empty() || valid_selection_id(id))
            && (model.is_empty() || valid_model_id(model)),
        "Choose a valid model and reasoning level."
    );
    // The flat fields are display values when an exact selection is present.
    validate_model_selection(new.model_selection.as_ref(), None, None, None)?;
    let mut seen = std::collections::HashSet::new();
    ensure!(
        new.secrets.len() <= crate::credentials::named::MAX_LISTED_SECRETS
            && new
                .secrets
                .iter()
                .all(|grant| !grant.id.is_empty() && seen.insert(&grant.id)),
        "Choose distinct saved machine secrets for this bot."
    );
    let draft = NewBot {
        id: new.id.clone(),
        name,
        icon,
        avatar_seed: new.avatar_seed.trim().chars().take(32).collect(),
        instructions: new.instructions.clone(),
        agent_id: agent_id.to_owned(),
        model_selection: new.model_selection.clone(),
        provider: provider.to_owned(),
        model: model.to_owned(),
        thinking_variant: thinking_variant.to_owned(),
        engine: new.engine.clone(),
        ask_first: kept_asks(&new.ask_first),
        tag: new
            .tag
            .as_deref()
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .map(str::to_owned),
        browser: new.browser,
        secrets: new.secrets.clone(),
        projects: new.projects.clone(),
        memory: new.memory,
    };
    ensure!(
        serde_json::to_vec(&draft)?.len() <= MAX_BOT_DRAFT_BYTES,
        "This bot's settings are too large."
    );
    Ok(draft)
}

/// Grants may name only projects this principal can use now, each at most once.
async fn checked_projects(
    database: &Database,
    principal: &Principal,
    projects: &BotProjects,
) -> Result<()> {
    let grants = &projects.rows;
    if grants.is_empty() {
        return Ok(());
    }
    let mut seen = std::collections::BTreeSet::new();
    ensure!(
        grants
            .iter()
            .all(|grant| seen.insert(grant.project_id.as_str())),
        "A project can be granted to a bot only once."
    );
    let available = Projects::new(database.clone()).list(principal).await?;
    ensure!(
        grants.iter().all(|grant| available
            .iter()
            .any(|project| project.id == grant.project_id)),
        "Choose a project that still exists."
    );
    Ok(())
}

/// The durable bots this principal owns, newest first.
pub async fn list(database: &Database, principal: &Principal) -> Result<Vec<Bot>> {
    bot_queries::list(database, principal.user_id()).await
}

/// When the owner last wrote to each owned bot; bots never written to are left out.
pub async fn activity(
    database: &Database,
    principal: &Principal,
) -> Result<Vec<kanto_contracts::bots::BotActivity>> {
    Ok(bot_queries::activity(database, principal.user_id())
        .await?
        .into_iter()
        .map(
            |(bot_id, last_user_message_at)| kanto_contracts::bots::BotActivity {
                bot_id,
                last_user_message_at,
            },
        )
        .collect())
}

/// One page of the owned roster, bounded by both row count and wire size.
pub async fn page(
    database: &Database,
    principal: &Principal,
    after: Option<&BotCursor>,
) -> Result<BotPage> {
    ensure!(
        after.is_none_or(|cursor| valid_selection_id(&cursor.id)),
        "Invalid bot list position."
    );
    let rows = bot_queries::page(database, principal.user_id(), after, BOT_PAGE_SIZE).await?;
    let mut bots = Vec::new();
    let mut bytes = 0;
    let mut more = false;
    for mut bot in rows {
        if bots.len() == BOT_PAGE_SIZE {
            more = true;
            break;
        }
        let mut size = serde_json::to_vec(&bot)?.len() + 1;
        if size > MAX_BOT_PAGE_BYTES {
            bot = unavailable_bot(bot);
            size = serde_json::to_vec(&bot)?.len() + 1;
        }
        if bytes + size > MAX_BOT_PAGE_BYTES {
            more = true;
            break;
        }
        bytes += size;
        bots.push(bot);
    }
    let next = bots.last().filter(|_| more).map(|bot| BotCursor {
        created_at: bot.created_at,
        id: bot.id.clone(),
    });
    Ok(BotPage { bots, next })
}

/// Count saved, non-retired hooks explicitly scoped to this owned bot.
pub async fn hook_count(
    caller: &crate::identity::caller::AuthenticatedCaller,
    bot: &str,
) -> Result<Option<u64>> {
    ensure!(
        caller.principal().is_admin(),
        "Bot hooks are not available."
    );
    let mut tx = caller.resources().store.database.transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    crate::storage::db::queries::hooks::count_for_bot(&mut tx, caller.principal().user_id(), bot)
        .await
}

/// Resolve a saved bot's effective context without starting a run or making copies.
pub async fn bot_context(
    caller: &crate::identity::caller::AuthenticatedCaller,
    id: &str,
) -> Result<kanto_contracts::bots::BotContext> {
    caller.verify().await?;
    let resources = caller.resources();
    let principal = caller.principal();
    let database = &resources.store.database;
    let bot = bot_queries::by_id(database, principal.user_id(), id)
        .await?
        .ok_or(UpdateError::NotFound)?;
    let named = crate::credentials::named::NamedSecrets::new(
        database.clone(),
        resources.credentials.clone(),
    );
    let context = project_tools::capture_context(database, principal, &bot, &named).await?;
    caller.verify().await?;
    let current = bot_queries::by_id(database, principal.user_id(), id)
        .await?
        .ok_or(UpdateError::NotFound)?;
    ensure!(current.revision == bot.revision, UpdateError::Conflict);
    Ok(context)
}

/// Read-only locked Live directory IDs for this owner's bot editor.
pub async fn bot_made_projects(
    caller: &crate::identity::caller::AuthenticatedCaller,
    bot: &str,
) -> anyhow::Result<Vec<String>> {
    let mut tx = caller.resources().store.database.transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    crate::storage::db::queries::projects::bot_made_directories(
        &mut tx,
        caller.principal().user_id(),
        bot,
    )
    .await
}

/// Retain the roster identity so owners can remove a bot whose saved settings
/// do not fit on the wire. A zero revision prevents saving these blank fields
/// over its real settings.
fn unavailable_bot(bot: Bot) -> Bot {
    let name: String = bot.name.chars().take(64).collect();
    Bot {
        id: bot.id,
        name: format!("{name} (settings unavailable)"),
        icon: "agent".into(),
        avatar_seed: String::new(),
        instructions: String::new(),
        agent_id: String::new(),
        model_selection: None,
        provider: String::new(),
        model: String::new(),
        thinking_variant: kanto_contracts::providers::ThinkingVariant::Medium
            .label()
            .into(),
        engine: EngineConfig::Host,
        ask_first: Vec::new(),
        tag: None,
        browser: false,
        secrets: Vec::new(),

        projects: BotProjects::default(),
        memory: kanto_contracts::memory::MemoryLayers::BOTH,
        revision: 0,
        created_at: bot.created_at,
    }
}

pub async fn by_id(database: &Database, principal: &Principal, id: &str) -> Result<Option<Bot>> {
    bot_queries::by_id(database, principal.user_id(), id).await
}

/// Eight random base36 characters, the seed a new bot's face is drawn from.
fn new_avatar_seed() -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut value = rand::random::<u64>();
    (0..8)
        .map(|_| {
            let digit = DIGITS[(value % 36) as usize] as char;
            value /= 36;
            digit
        })
        .collect()
}

/// A client-picked ID uses the same random UUID format as a server-picked ID.
pub(crate) fn valid_new_id(id: &str) -> bool {
    id.strip_prefix("bot_")
        .and_then(|raw| uuid::Uuid::parse_str(raw).ok().map(|uuid| (raw, uuid)))
        .is_some_and(|(raw, uuid)| uuid.get_version_num() == 4 && uuid.simple().to_string() == raw)
}

/// Check provider identity at the user-facing creation boundary. A pool alias
/// has no provider of its own; its flat fields are display data.
pub async fn validate_new_bot_provider(
    database: &Database,
    principal: &Principal,
    draft: &NewBot,
) -> Result<()> {
    use kanto_contracts::providers::pools::ModelSelection;

    let (provider, account_id) = match &draft.model_selection {
        Some(ModelSelection::PoolAlias { .. }) => {
            ensure!(
                matches!(draft.provider.trim(), "" | "Pools"),
                "Choose an available model."
            );
            return Ok(());
        }
        Some(ModelSelection::Direct {
            provider_id,
            account_id,
            ..
        }) => {
            ensure!(
                draft.provider.trim().is_empty() || draft.provider.trim() == provider_id,
                "Choose an available model."
            );
            (provider_id.as_str(), Some(account_id.as_str()))
        }
        None => (draft.provider.trim(), None),
    };
    if provider.is_empty() && account_id.is_none() {
        return Ok(());
    }
    ensure!(
        crate::providers::adapters::find_adapter(provider, "").is_some(),
        "Choose an available model."
    );
    let accounts = crate::providers::accounts::observation::owned_accounts(
        database,
        principal.user_id(),
        provider,
    )
    .await?;
    let mut eligible = accounts.iter().filter(|account| {
        account.enabled
            && account_id.is_none_or(|id| account.id == id)
            && crate::providers::adapters::find_adapter(provider, &account.method)
                .is_some_and(|adapter| account.credential_present || !adapter.requires_credential())
    });
    ensure!(
        eligible.next().is_some() && eligible.next().is_none(),
        "Choose an available model."
    );
    Ok(())
}

pub async fn create(database: &Database, principal: &Principal, new: &NewBot) -> Result<Bot> {
    let new = normalize(new)?;
    checked_projects(database, principal, &new.projects).await?;
    let now = crate::storage::unix_timestamp()? as i64;
    // Random rather than derived from owner, name and time: two same-named bots
    // created in one second must not collide on the durable primary key.
    let id = match new.id {
        Some(id) => {
            ensure!(valid_new_id(&id), "Invalid new bot ID.");
            id
        }
        None => format!("bot_{}", uuid::Uuid::new_v4().simple()),
    };
    let bot = Bot {
        id,
        name: new.name,
        icon: new.icon,
        avatar_seed: if new.avatar_seed.is_empty() {
            new_avatar_seed()
        } else {
            new.avatar_seed
        },
        instructions: new.instructions,
        agent_id: new.agent_id,
        model_selection: new.model_selection,
        provider: new.provider,
        model: new.model,
        thinking_variant: new.thinking_variant,
        engine: new.engine,
        ask_first: new.ask_first,
        tag: new.tag,
        browser: new.browser,
        secrets: new.secrets,
        projects: new.projects,
        memory: new
            .memory
            .unwrap_or_else(kanto_contracts::memory::MemoryLayers::bot_default),
        revision: 1,
        created_at: now,
    };
    bot_queries::insert(database, principal.user_id(), &bot).await
}

/// Save against the editor's original revision. The identity and its threads stay.
pub async fn update(
    database: &Database,
    principal: &Principal,
    request: &UpdateBot,
) -> Result<Bot> {
    ensure!(
        request.expected_revision > 0 && request.expected_revision < i64::MAX,
        UpdateError::InvalidRevision
    );
    ensure!(
        request.draft.id.is_none(),
        "A saved bot’s ID cannot be changed."
    );
    let request = UpdateBot {
        draft: normalize(&request.draft)?,
        ..request.clone()
    };
    checked_projects(database, principal, &request.draft.projects).await?;
    if let Some(bot) = bot_queries::update(database, principal.user_id(), &request).await? {
        return Ok(bot);
    }
    // A foreign bot and a missing bot are indistinguishable to this principal.
    if by_id(database, principal, &request.id).await?.is_none() {
        return Err(UpdateError::NotFound.into());
    }
    Err(UpdateError::Conflict.into())
}

/// Preview an owned bot's belongings before deletion.
pub async fn belongings(
    database: &Database,
    principal: &Principal,
    id: &str,
) -> Result<BotBelongings> {
    bot_queries::belongings(database, principal.user_id(), id)
        .await?
        .ok_or_else(|| UpdateError::NotFound.into())
}

pub async fn started_chats(
    caller: &crate::identity::caller::AuthenticatedCaller,
    id: &str,
    before: Option<i64>,
) -> Result<kanto_contracts::bots::BotStartedChats> {
    caller.verify().await?;
    let principal = caller.principal();
    ensure!(
        principal.is_admin() && valid_selection_id(id) && before.is_none_or(|id| id > 0),
        "Invalid bot chat lookup."
    );
    crate::storage::db::queries::conversations::transcript::bot_started_chats(
        &caller.resources().store.database,
        principal.user_id(),
        id,
        before.unwrap_or(i64::MAX),
    )
    .await
}

/// What the bot did lately, newest first: runs started, finished or failed,
/// schedules that fired, chats it wrote in. `before` is the previous page's `next`.
pub async fn events(
    database: &Database,
    principal: &Principal,
    id: &str,
    before: Option<kanto_contracts::bots::BotEventCursor>,
) -> Result<kanto_contracts::bots::BotEvents> {
    ensure!(
        principal.is_admin()
            && valid_selection_id(id)
            && before
                .as_ref()
                .is_none_or(|cursor| !cursor.id.is_empty() && cursor.id.len() <= 160),
        "Invalid bot activity lookup."
    );
    if bot_queries::by_id(database, principal.user_id(), id)
        .await?
        .is_none()
    {
        return Err(UpdateError::NotFound.into());
    }
    crate::storage::db::queries::conversations::bot_events::page(
        database,
        principal.user_id(),
        id,
        before.as_ref(),
    )
    .await
}

/// Delete a bot and retire its schedules and channels. Its threads survive as ordinary chats.
pub async fn delete(
    database: &Database,
    principal: &Principal,
    id: &str,
    projects: kanto_contracts::bots::BotProjectDeletion,
) -> Result<()> {
    ensure!(
        bot_queries::delete(database, principal.user_id(), id, projects).await?,
        "That bot no longer exists."
    );
    Ok(())
}

/// Bind a newly admitted thread, or reaffirm its existing identity. A run may
/// never replace that identity, including during competing admissions.
pub async fn set_chat_bot(
    database: &Database,
    principal: &Principal,
    chat_id: i64,
    bot_id: &str,
) -> Result<()> {
    ensure!(
        bot_queries::set_chat_bot(database, principal.user_id(), chat_id, bot_id).await?,
        "This chat's bot isn't available."
    );
    Ok(())
}

/// Every bot in the chat, lead first, after checking each is this principal's.
pub(crate) async fn authorized_members(
    database: &Database,
    principal: &Principal,
    chat_id: i64,
) -> Result<Vec<Bot>> {
    bot_queries::chat_bots(database, principal.user_id(), chat_id).await
}

fn select_member(members: Vec<Bot>, requested: Option<&str>) -> Result<Option<Bot>> {
    match requested {
        Some(id) => {
            ensure!(
                !id.trim().is_empty(),
                "Selected bot is unavailable; choose a bot explicitly."
            );
            let bot = members.into_iter().find(|bot| bot.id == id);
            ensure!(
                bot.is_some(),
                "Starting a run cannot change a thread's bot identity; open the intended bot's own thread."
            );
            Ok(bot)
        }
        None => Ok(members.into_iter().next()),
    }
}

/// Resolve the bot that answers a run when no one is @mentioned: the requested member,
/// else the chat's lead. A run may not bring in a bot the chat does not hold.
pub async fn resolve_for_run(
    database: &Database,
    principal: &Principal,
    chat_id: i64,
    requested: Option<&str>,
) -> Result<Option<Bot>> {
    if chat_id > 0 {
        return select_member(
            authorized_members(database, principal, chat_id).await?,
            requested,
        );
    }
    ensure!(
        !requested.is_some_and(|id| id.trim().is_empty()),
        "Selected bot is unavailable; choose a bot explicitly."
    );
    match requested {
        Some(id) => Ok(Some(by_id(database, principal, id).await?.ok_or_else(
            || anyhow::anyhow!("Selected bot is unavailable; choose a bot explicitly."),
        )?)),
        None => Ok(None),
    }
}

/// The outcome of routing one message.
pub struct Routed {
    /// The bot that answers now; None in a chat with no bots.
    pub bot: Option<Bot>,
    /// Bots the message also @mentioned, to answer after `bot`, in order.
    pub later: Vec<String>,
    /// Whether the chat holds several bots. Each then answers with its own agent and
    /// model, never the composer's pick for another.
    pub group: bool,
    /// Existing membership used to decide this turn, checked again before saving it.
    pub(crate) members: Option<Vec<String>>,
}

/// Who answers a message and who follows. A group chat sends the message to every
/// member it @mentions, in order; with no mention the requested member or the lead
/// answers alone.
pub async fn route_turn(
    database: &Database,
    principal: &Principal,
    chat_id: i64,
    requested: Option<&str>,
    prompt: &str,
) -> Result<Routed> {
    if chat_id <= 0 {
        return Ok(Routed {
            bot: resolve_for_run(database, principal, chat_id, requested).await?,
            later: Vec::new(),
            group: false,
            members: None,
        });
    }
    let members = authorized_members(database, principal, chat_id).await?;
    let group = members.len() > 1;
    let member_ids = Some(members.iter().map(|bot| bot.id.clone()).collect());
    if group {
        let mut named = routing::mentioned(prompt, &members)?;
        if !named.is_empty() {
            let first = named.remove(0);
            return Ok(Routed {
                bot: members.into_iter().find(|bot| bot.id == first),
                later: named,
                group,
                members: member_ids,
            });
        }
    }
    Ok(Routed {
        bot: select_member(members, requested)?,
        later: Vec::new(),
        group,
        members: member_ids,
    })
}

/// Reopen conversational history, not an independently executing task.
pub async fn newest_chat(
    database: &Database,
    principal: &Principal,
    bot_id: &str,
) -> Result<Option<i64>> {
    bot_queries::newest_chat(database, principal.user_id(), bot_id).await
}

#[cfg(all(test, unix))]
mod changes_tests;
#[cfg(all(test, unix))]
mod projects_tests;
#[cfg(all(test, unix))]
mod requests_tests;
#[cfg(test)]
mod tests;
