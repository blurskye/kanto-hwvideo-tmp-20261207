//! Durable bot identity and thread-binding storage. Bot naming/icon policy,
//! identity derivation and run resolution stay with the bots domain owner;
//! this module only performs explicit principal-scoped reads/writes.

use crate::storage::db::{Database, Transaction};
use anyhow::Context;
use kanto_contracts::{
    bots::{Bot, BotBelongings, BotCursor, BotProjects, EngineConfig, ProjectGrant, UpdateBot},
    connectors::{ConnectorLifecycle, LifecycleAction},
    events::{AppEvent, ChangeDomain},
};

#[derive(sqlx::FromRow)]
struct BotRow {
    id: String,
    name: String,
    icon: String,
    instructions: String,
    agent_id: String,
    provider: String,
    model: String,
    thinking_variant: String,
    engine: String,
    ask_first: String,
    project_grants: String,
    created_at: i64,
    revision: i64,
    secrets: String,
    avatar_seed: String,
    model_selection: Option<String>,
    tag: Option<String>,
    browser: bool,
    memory: String,
}

/// A stored row whose engine setting cannot be read is an error, never a Host run.
fn bot(mut row: BotRow) -> anyhow::Result<Bot> {
    kanto_platform::avatar::clear_invalid(&mut row.icon);
    Ok(Bot {
        tag: row.tag,
        browser: row.browser,
        id: row.id,
        name: row.name,
        icon: row.icon,
        instructions: row.instructions,
        agent_id: row.agent_id,
        memory: serde_json::from_str(&row.memory).context("Invalid saved bot memory layers")?,
        provider: row.provider,
        model: row.model,
        thinking_variant: row.thinking_variant,
        engine: serde_json::from_str::<EngineConfig>(&row.engine)
            .context("Bot engine setting is unreadable.")?,
        ask_first: serde_json::from_str(&row.ask_first)
            .context("Bot permissions are unreadable.")?,
        // Unreadable grants grant nothing, so a damaged row fails closed.
        projects: serde_json::from_str(&row.project_grants).unwrap_or_default(),
        created_at: row.created_at,
        revision: row.revision,
        secrets: serde_json::from_str(&row.secrets)?,
        avatar_seed: row.avatar_seed,
        model_selection: row
            .model_selection
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .context("Choose the bot’s model again.")?,
    })
}

const LIST_SQL: &str = "select id,name,icon,instructions,agent_id,provider,model,thinking_variant,engine,ask_first,project_grants,created_at,revision,secrets,avatar_seed,model_selection,tag,browser,memory from bots where principal_id=$1 order by created_at desc, id desc";
const BY_ID_SQL: &str = "select id,name,icon,instructions,agent_id,provider,model,thinking_variant,engine,ask_first,project_grants,created_at,revision,secrets,avatar_seed,model_selection,tag,browser,memory from bots where principal_id=$1 and id=$2";
const FOR_CHAT_SQL: &str = "select id,name,icon,instructions,agent_id,provider,model,thinking_variant,engine,ask_first,project_grants,created_at,revision,secrets,avatar_seed,model_selection,tag,browser,memory from bots where id=(select bot_id from chat_bots where chat_id=$1 order by position,bot_id limit 1)";
const CHAT_BOTS_SQL: &str = "select b.principal_id=$2 as owned,b.id,b.name,b.icon,b.instructions,b.agent_id,b.provider,b.model,b.thinking_variant,b.engine,b.ask_first,b.project_grants,b.created_at,b.revision,b.secrets,b.avatar_seed,b.model_selection,b.tag,b.browser,b.memory from chat_bots cb join bots b on b.id=cb.bot_id where cb.chat_id=$1 order by cb.position,cb.bot_id";

/// Most bots one chat can hold.
pub const MAX_CHAT_BOTS: i64 = 8;

/// The durable bots one principal owns, newest first.
pub async fn list(database: &Database, principal_id: &str) -> anyhow::Result<Vec<Bot>> {
    let rows: Vec<BotRow> = {
        let pool = database.pool();
        sqlx::query_as(LIST_SQL)
            .bind(principal_id)
            .fetch_all(pool)
            .await?
    };
    rows.into_iter().map(bot).collect()
}

pub async fn page(
    database: &Database,
    principal_id: &str,
    after: Option<&BotCursor>,
    limit: usize,
) -> anyhow::Result<Vec<Bot>> {
    let rows: Vec<BotRow> = sqlx::query_as(
        "select id,name,icon,instructions,agent_id,provider,model,thinking_variant,engine,ask_first,project_grants,created_at,revision,secrets,avatar_seed,model_selection,tag,browser,memory
         from bots where principal_id=$1 and ($2 is null or (created_at,id)<($2,$3))
         order by created_at desc,id desc limit $4",
    )
    .bind(principal_id)
    .bind(after.map(|cursor| cursor.created_at))
    .bind(after.map(|cursor| cursor.id.as_str()))
    .bind(i64::try_from(limit + 1)?)
    .fetch_all(database.pool())
    .await?;
    rows.into_iter().map(bot).collect()
}

/// Newest owner-typed message per owned bot. Scheduled, delegated, connector and
/// bot-to-bot input is not the owner writing, so it does not move a bot up.
pub async fn activity(
    database: &Database,
    principal_id: &str,
) -> anyhow::Result<Vec<(String, i64)>> {
    Ok(sqlx::query_as(
        "select b.id,cast(strftime('%s',max(m.created_at)) as bigint)
         from bots b
         join chat_bots cb on cb.bot_id=b.id
         join messages m on m.chat_id=cb.chat_id and m.role='user'
         left join agent_runs r on r.id=m.run_id and r.chat_id=m.chat_id
         where b.principal_id=$1
           and not exists(select 1 from schedule_effect_authority_captures c where c.run_id=m.run_id)
           and (r.id is null or (r.parent_run_id is null
             and json_type(case when json_valid(r.request_json) then r.request_json end,'$.connector_delegation') is not 'object'))
         group by b.id
         order by 2 desc,b.id",
    )
    .bind(principal_id)
    .fetch_all(database.pool())
    .await?)
}

pub async fn by_id(
    database: &Database,
    principal_id: &str,
    id: &str,
) -> anyhow::Result<Option<Bot>> {
    owned_bot(database.pool(), principal_id, id).await
}

pub(crate) async fn by_id_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal_id: &str,
    id: &str,
) -> anyhow::Result<Option<Bot>> {
    owned_bot(&mut **tx.transaction_mut(), principal_id, id).await
}

async fn owned_bot<'e>(
    executor: impl sqlx::SqliteExecutor<'e>,
    principal_id: &str,
    id: &str,
) -> anyhow::Result<Option<Bot>> {
    let found: Option<BotRow> = sqlx::query_as(BY_ID_SQL)
        .bind(principal_id)
        .bind(id)
        .fetch_optional(executor)
        .await?;
    found.map(bot).transpose()
}

pub async fn insert(database: &Database, principal_id: &str, bot: &Bot) -> anyhow::Result<Bot> {
    let mut bot = bot.clone();
    let mut tx = database.write_transaction().await?;
    fill_effort_in(
        &mut tx,
        principal_id,
        bot.model_selection.as_ref(),
        &bot.provider,
        &bot.model,
        &mut bot.thinking_variant,
    )
    .await?;
    let query = "insert into bots(id,principal_id,name,icon,instructions,agent_id,provider,model,thinking_variant,engine,ask_first,project_grants,created_at,revision,secrets,avatar_seed,model_selection,tag,browser,memory) values($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20)";
    check_secret_grants(&mut tx, principal_id, &bot.secrets).await?;
    let engine = serde_json::to_string(&bot.engine)?;
    {
        let pool = &mut **tx.transaction_mut();
        sqlx::query(query)
            .bind(&bot.id)
            .bind(principal_id)
            .bind(&bot.name)
            .bind(&bot.icon)
            .bind(&bot.instructions)
            .bind(&bot.agent_id)
            .bind(&bot.provider)
            .bind(&bot.model)
            .bind(&bot.thinking_variant)
            .bind(engine)
            .bind(serde_json::to_string(&bot.ask_first)?)
            .bind(serde_json::to_string(&bot.projects)?)
            .bind(bot.created_at)
            .bind(bot.revision)
            .bind(serde_json::to_string(&bot.secrets)?)
            .bind(&bot.avatar_seed)
            .bind(
                bot.model_selection
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
            )
            .bind(&bot.tag)
            .bind(bot.browser)
            .bind(serde_json::to_string(&bot.memory)?)
            .execute(pool)
            .await?;
    }
    tx.publish(
        principal_id,
        AppEvent::DataChanged {
            domain: ChangeDomain::Sidebar,
        },
    );
    tx.commit().await?;
    Ok(bot)
}

/// The revision predicate and increment are one atomic write. RETURNING gives
/// this edit's saved version, not a later competing editor's read-back.
pub async fn update(
    database: &Database,
    principal_id: &str,
    request: &UpdateBot,
) -> anyhow::Result<Option<Bot>> {
    let mut tx = database.write_transaction().await?;
    let query = "update bots set name=$3,icon=$4,instructions=$5,agent_id=$6,provider=$7,model=$8,thinking_variant=$9,engine=$10,ask_first=$11,project_grants=$12,secrets=$14,avatar_seed=$15,model_selection=$16,tag=$17,browser=$18,memory=$19,revision=revision+1 where principal_id=$1 and id=$2 and revision=$13 and revision>0 and revision<9223372036854775807 returning id,name,icon,instructions,agent_id,provider,model,thinking_variant,engine,ask_first,project_grants,created_at,revision,secrets,avatar_seed,model_selection,tag,browser,memory";
    let draft = &request.draft;
    // Check CAS before validating grants: a namespace deletion increments the
    // revision, so a stale editor gets the ordinary bot conflict.
    let revision: Option<i64> =
        sqlx::query_scalar("select revision from bots where principal_id=$1 and id=$2")
            .bind(principal_id)
            .bind(&request.id)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    if revision != Some(request.expected_revision) {
        return Ok(None);
    }
    check_secret_grants(&mut tx, principal_id, &draft.secrets).await?;
    let projects = &draft.projects;
    let mut effort = draft.thinking_variant.clone();
    fill_effort_in(
        &mut tx,
        principal_id,
        draft.model_selection.as_ref(),
        &draft.provider,
        &draft.model,
        &mut effort,
    )
    .await?;
    let engine = serde_json::to_string(&draft.engine)?;
    let saved: Option<BotRow> = sqlx::query_as(query)
        .bind(principal_id)
        .bind(&request.id)
        .bind(&draft.name)
        .bind(&draft.icon)
        .bind(&draft.instructions)
        .bind(&draft.agent_id)
        .bind(&draft.provider)
        .bind(&draft.model)
        .bind(effort)
        .bind(engine)
        .bind(serde_json::to_string(&draft.ask_first)?)
        .bind(serde_json::to_string(&projects)?)
        .bind(request.expected_revision)
        .bind(serde_json::to_string(&draft.secrets)?)
        .bind(&draft.avatar_seed)
        .bind(
            draft
                .model_selection
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
        )
        .bind(&draft.tag)
        .bind(draft.browser)
        .bind(serde_json::to_string(&draft.memory.unwrap_or_else(
            kanto_contracts::memory::MemoryLayers::bot_default,
        ))?)
        .fetch_optional(&mut **tx.transaction_mut())
        .await?;
    if saved.is_some() {
        tx.publish(
            principal_id,
            AppEvent::DataChanged {
                domain: ChangeDomain::Sidebar,
            },
        );
    }
    tx.commit().await?;
    saved.map(bot).transpose()
}

/// Allow on a bot's project request: add a copy grant, the same row as one
/// chosen on the bot's page. A project the bot already reaches stays as it is.
pub(crate) async fn grant_project_in(
    tx: &mut Transaction<'_>,
    principal_id: &str,
    bot_id: &str,
    project_id: &str,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        super::projects::visible_workspace_in(tx, principal_id, Some(project_id), None)
            .await?
            .is_some(),
        "That project is no longer available."
    );
    let grants: Option<String> =
        sqlx::query_scalar("select project_grants from bots where id=$1 and principal_id=$2")
            .bind(bot_id)
            .bind(principal_id)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    // Read the way a bot row is read, so an unreadable value means no grants.
    let mut grants: BotProjects =
        serde_json::from_str(&grants.context("That bot no longer exists.")?).unwrap_or_default();
    if grants.reaches(project_id) {
        return Ok(());
    }
    grants.rows.push(ProjectGrant::new(project_id.to_owned()));
    sqlx::query(
        "update bots set project_grants=$3,revision=revision+1 where id=$1 and principal_id=$2",
    )
    .bind(bot_id)
    .bind(principal_id)
    .bind(serde_json::to_string(&grants)?)
    .execute(&mut **tx.transaction_mut())
    .await?;
    tx.publish(
        principal_id,
        AppEvent::DataChanged {
            domain: ChangeDomain::Sidebar,
        },
    );
    Ok(())
}

async fn check_secret_grants(
    tx: &mut Transaction<'_>,
    principal: &str,
    grants: &[kanto_contracts::bots::SecretGrant],
) -> anyhow::Result<()> {
    for grant in grants {
        let owned: bool = sqlx::query_scalar(
            "select exists(select 1 from named_secrets where id=$1 and principal_id=$2
             and not deleted and json_extract(definition,'$.owner.kind')='you')",
        )
        .bind(&grant.id)
        .bind(principal)
        .fetch_one(&mut **tx.transaction_mut())
        .await?;
        anyhow::ensure!(owned, "Choose a saved machine secret.");
    }
    Ok(())
}

pub(crate) async fn names_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal_id: &str,
) -> anyhow::Result<Vec<(String, String)>> {
    Ok(
        sqlx::query_as("select id,name from bots where principal_id=$1 order by created_at,id")
            .bind(principal_id)
            .fetch_all(&mut **tx.transaction_mut())
            .await?,
    )
}

pub(crate) async fn exists_in(tx: &mut Transaction<'_>, id: &str) -> anyhow::Result<bool> {
    Ok(
        sqlx::query_scalar("select exists(select 1 from bots where id=$1)")
            .bind(id)
            .fetch_one(&mut **tx.transaction_mut())
            .await?,
    )
}

pub(crate) async fn owned_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal: &str,
    id: &str,
) -> anyhow::Result<bool> {
    Ok(
        sqlx::query_scalar("select exists(select 1 from bots where principal_id=$1 and id=$2)")
            .bind(principal)
            .bind(id)
            .fetch_one(&mut **tx.transaction_mut())
            .await?,
    )
}

/// Select exactly the owned, non-retired relationships the delete will remove.
pub(crate) async fn belongings(
    database: &Database,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<BotBelongings>> {
    let mut tx = database.transaction().await?;
    if !owned_in(&mut tx, principal, id).await? {
        return Ok(None);
    }
    let schedules = super::schedules::for_bot_in(&mut tx, principal, id).await?;
    let channels = super::connectors::for_bot_in(&mut tx, principal, id).await?;
    let secrets = super::credentials::named::count_owned_by_bot(&mut tx, principal, id).await?;
    let projects = super::projects::owned_bot_projects(&mut tx, principal, id)
        .await?
        .len()
        .try_into()?;
    tx.commit().await?;
    Ok(Some(BotBelongings {
        schedules: schedules.len().try_into()?,
        channels: channels.len().try_into()?,
        secrets,
        projects,
    }))
}

pub async fn delete(
    database: &Database,
    principal_id: &str,
    id: &str,
    projects: kanto_contracts::bots::BotProjectDeletion,
) -> anyhow::Result<bool> {
    let mut tx = database.write_transaction().await?;
    if !owned_in(&mut tx, principal_id, id).await? {
        return Ok(false);
    }
    let now = crate::storage::unix_timestamp()? as i64;
    for schedule in super::schedules::for_bot_in(&mut tx, principal_id, id).await? {
        anyhow::ensure!(
            super::schedules::retire(&mut tx, principal_id, &schedule, now).await?,
            "Couldn't remove the bot's schedule."
        );
    }
    for (id, expected_revision) in super::connectors::for_bot_in(&mut tx, principal_id, id).await? {
        super::connectors::lifecycle(
            &mut tx,
            principal_id,
            &ConnectorLifecycle {
                id,
                expected_revision,
                action: LifecycleAction::Remove,
            },
            now,
        )
        .await?;
    }
    if projects == kanto_contracts::bots::BotProjectDeletion::DeleteProjects {
        for project in super::projects::owned_bot_projects(&mut tx, principal_id, id).await? {
            anyhow::ensure!(
                super::projects::forget_owned_project(&mut tx, principal_id, &project).await?
                    == Some(true),
                "Couldn't delete a project made by this bot."
            );
        }
    }
    super::credentials::named::delete_owned_by_bot(&mut tx, principal_id, id, now).await?;
    sqlx::query("delete from bots where principal_id=$1 and id=$2")
        .bind(principal_id)
        .bind(id)
        .execute(&mut **tx.transaction_mut())
        .await?;
    if super::configuration::drop_bot_stack_in(&mut tx, id).await? {
        tx.publish(
            principal_id,
            AppEvent::DataChanged {
                domain: ChangeDomain::Configuration,
            },
        );
    }
    tx.publish(
        principal_id,
        AppEvent::DataChanged {
            domain: ChangeDomain::Sidebar,
        },
    );
    tx.commit().await?;
    Ok(true)
}

/// Bind a newly admitted thread to its first bot, or reaffirm a bot it already has.
/// A run never adds a second bot; `add_to_chat` does that on purpose.
pub async fn set_chat_bot(
    database: &Database,
    principal_id: &str,
    chat_id: i64,
    bot_id: &str,
) -> anyhow::Result<bool> {
    let mut tx = database.write_transaction().await?;
    let bound = bind_in(&mut tx, principal_id, chat_id, bot_id).await?;
    tx.commit().await?;
    Ok(bound)
}

/// `set_chat_bot` inside the caller's transaction.
pub(crate) async fn bind_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal_id: &str,
    chat_id: i64,
    bot_id: &str,
) -> anyhow::Result<bool> {
    let conn = &mut **tx.transaction_mut();
    let changed = sqlx::query("insert into chat_bots(chat_id,bot_id,position) select $1,$2,0 where exists(select 1 from chats where id=$1) and exists(select 1 from bots where id=$2 and principal_id=$3) and not exists(select 1 from chat_bots where chat_id=$1)")
        .bind(chat_id)
        .bind(bot_id)
        .bind(principal_id)
        .execute(&mut *conn)
        .await?
        .rows_affected();
    let bound = sqlx::query_scalar(
        "select exists(select 1 from chat_bots cb join bots b on b.id=cb.bot_id where cb.chat_id=$1 and cb.bot_id=$2 and b.principal_id=$3)",
    )
    .bind(chat_id)
    .bind(bot_id)
    .bind(principal_id)
    .fetch_one(&mut *conn)
    .await?;
    if changed > 0 {
        tx.publish(
            principal_id,
            AppEvent::DataChanged {
                domain: ChangeDomain::Sidebar,
            },
        );
    }
    Ok(bound)
}

/// The chat's lead bot. Internal lookup only; public run resolution must check the principal.
pub(crate) async fn for_chat(database: &Database, chat_id: i64) -> anyhow::Result<Option<Bot>> {
    let found: Option<BotRow> = {
        let pool = database.pool();
        sqlx::query_as(FOR_CHAT_SQL)
            .bind(chat_id)
            .fetch_optional(pool)
            .await?
    };
    found.map(bot).transpose()
}

/// Every bot in the chat, lead first. Refuse rather than hide foreign members.
pub(crate) async fn chat_bots(
    database: &Database,
    principal_id: &str,
    chat_id: i64,
) -> anyhow::Result<Vec<Bot>> {
    #[derive(sqlx::FromRow)]
    struct Member {
        owned: bool,
        #[sqlx(flatten)]
        row: BotRow,
    }

    let rows: Vec<Member> = sqlx::query_as(CHAT_BOTS_SQL)
        .bind(chat_id)
        .bind(principal_id)
        .fetch_all(database.pool())
        .await?;
    if rows.iter().any(|member| !member.owned) {
        return Err(crate::conversations::ChatUnavailable.into());
    }
    rows.into_iter().map(|member| bot(member.row)).collect()
}

pub(crate) async fn membership_matches_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal_id: &str,
    chat_id: i64,
    expected: &[String],
) -> anyhow::Result<bool> {
    let members: Vec<(String, bool)> = sqlx::query_as(
        "select cb.bot_id,b.principal_id=$2 from chat_bots cb join bots b on b.id=cb.bot_id where cb.chat_id=$1 order by cb.position,cb.bot_id",
    )
    .bind(chat_id)
    .bind(principal_id)
    .fetch_all(&mut **tx.transaction_mut())
    .await?;
    Ok(members.len() == expected.len()
        && members
            .iter()
            .zip(expected)
            .all(|((id, owned), expected)| *owned && id == expected))
}

/// The bot ids of each listed chat, lead first. Chats without bots are absent.
pub async fn bot_ids_for(
    database: &Database,
    chat_ids: &[i64],
) -> anyhow::Result<std::collections::HashMap<i64, Vec<String>>> {
    let mut found = std::collections::HashMap::<i64, Vec<String>>::new();
    if chat_ids.is_empty() {
        return Ok(found);
    }
    let rows: Vec<(i64, String)> = sqlx::query_as("select chat_id,bot_id from chat_bots where chat_id in (select value from json_each($1)) order by chat_id,position,bot_id")
        .bind(serde_json::to_string(chat_ids)?)
        .fetch_all(database.pool())
        .await?;
    for (chat, bot) in rows {
        found.entry(chat).or_default().push(bot);
    }
    Ok(found)
}

/// Check the chat's kind, current project and members in the writer
/// that is about to change its membership.
async fn editable_chat_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal_id: &str,
    chat_id: i64,
) -> anyhow::Result<Option<i64>> {
    let project: Option<Option<i64>> =
        sqlx::query_scalar("select project_id from chats where id=$1")
            .bind(chat_id)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    let project = project.context("Chat was not found.")?;
    let connector: bool =
        sqlx::query_scalar("select exists(select 1 from connector_conversations where chat_id=$1)")
            .bind(chat_id)
            .fetch_one(&mut **tx.transaction_mut())
            .await?;
    anyhow::ensure!(!connector, "A connector chat keeps its one bot.");
    let owners = super::tasks::views::task_chat_owners_in(tx, chat_id).await?;
    anyhow::ensure!(
        owners.iter().all(|owner| owner == principal_id),
        "Task is unavailable."
    );
    anyhow::ensure!(owners.is_empty(), "A task chat keeps its one bot.");
    let foreign: bool = sqlx::query_scalar("select exists(select 1 from chat_bots cb join bots b on b.id=cb.bot_id where cb.chat_id=$1 and b.principal_id<>$2)")
        .bind(chat_id)
        .bind(principal_id)
        .fetch_one(&mut **tx.transaction_mut())
        .await?;
    anyhow::ensure!(
        !foreign,
        "This bot thread is not available to this principal."
    );
    Ok(project)
}

/// Add an owned bot to a chat as its last bot. Adding one already there changes nothing.
/// Returns the chat's bot ids afterwards.
pub async fn add_to_chat(
    database: &Database,
    principal_id: &str,
    chat_id: i64,
    bot_id: &str,
) -> anyhow::Result<Vec<String>> {
    anyhow::ensure!(chat_id > 0, "Chat was not found.");
    let mut tx = database.write_transaction().await?;
    let project = editable_chat_in(&mut tx, principal_id, chat_id).await?;
    let fixed = super::projects::bot_made_directories(&mut tx, principal_id, bot_id).await?;
    let changed = {
        let conn = &mut **tx.transaction_mut();
        let projects: Option<String> =
            sqlx::query_scalar("select project_grants from bots where id=$1 and principal_id=$2")
                .bind(bot_id)
                .bind(principal_id)
                .fetch_optional(&mut *conn)
                .await?;
        let projects = projects.context("That bot no longer exists.")?;
        if let Some(project) = project {
            let directory: Option<(Option<String>, Option<String>, Option<bool>)> = sqlx::query_as(
                "select w.id,w.label,w.forgotten=0 and w.id not in (select workspace_id from scratch_folders)
                 from projects p
                 left join project_owners o on o.project_id=p.id
                 left join project_directories d on d.project_id=p.id and d.principal_id=$2
                 left join workspaces w on w.id=d.directory_id and w.principal_id=$2
                 where p.id=$1 and (o.principal_id is null or o.principal_id=$2)
                   and exists(select 1 from users where id=$2 and enabled and role='admin')",
            )
            .bind(project)
            .bind(principal_id)
            .fetch_optional(&mut *conn)
            .await?;
            if let (Some(id), Some(label), available) =
                directory.context("Chat project is unavailable or not authorized.")?
            {
                let grants: BotProjects = serde_json::from_str(&projects).unwrap_or_default();
                anyhow::ensure!(
                    available == Some(true) && grants.reaches(&id)
                        || fixed.binary_search(&id).is_ok(),
                    "This bot can't use {label}."
                );
            }
        }
        let count: i64 =
            sqlx::query_scalar("select count(*) from chat_bots where chat_id=$1 and bot_id<>$2")
                .bind(chat_id)
                .bind(bot_id)
                .fetch_one(&mut *conn)
                .await?;
        anyhow::ensure!(
            count < MAX_CHAT_BOTS,
            "A chat holds at most {MAX_CHAT_BOTS} bots."
        );
        sqlx::query("insert or ignore into chat_bots(chat_id,bot_id,position) select $1,$2,coalesce((select max(position)+1 from chat_bots where chat_id=$1),0) where exists(select 1 from chats where id=$1)")
            .bind(chat_id)
            .bind(bot_id)
            .execute(&mut *conn)
            .await?
            .rows_affected()
    };
    let ids = chat_bot_ids_in(&mut tx, chat_id).await?;
    if changed > 0 {
        tx.publish(
            principal_id,
            AppEvent::DataChanged {
                domain: ChangeDomain::Sidebar,
            },
        );
    }
    tx.commit().await?;
    Ok(ids)
}

/// Take a bot out of a chat. The last bot leaving makes it a plain chat.
/// Returns the chat's bot ids afterwards.
pub async fn remove_from_chat(
    database: &Database,
    principal_id: &str,
    chat_id: i64,
    bot_id: &str,
) -> anyhow::Result<Vec<String>> {
    anyhow::ensure!(chat_id > 0, "Chat was not found.");
    let mut tx = database.write_transaction().await?;
    editable_chat_in(&mut tx, principal_id, chat_id).await?;
    let changed = sqlx::query("delete from chat_bots where chat_id=$1 and bot_id=$2 and exists(select 1 from bots where id=$2 and principal_id=$3)")
        .bind(chat_id)
        .bind(bot_id)
        .bind(principal_id)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
    anyhow::ensure!(changed > 0, "That bot isn't in this chat.");
    sqlx::query("delete from chat_bot_turns where chat_id=$1 and bot_id=$2 and exists(select 1 from bots where id=$2 and principal_id=$3)")
        .bind(chat_id)
        .bind(bot_id)
        .bind(principal_id)
        .execute(&mut **tx.transaction_mut())
        .await?;
    let ids = chat_bot_ids_in(&mut tx, chat_id).await?;
    tx.publish(
        principal_id,
        AppEvent::DataChanged {
            domain: ChangeDomain::Sidebar,
        },
    );
    tx.commit().await?;
    Ok(ids)
}

/// The name of each bot that wrote in the chat, for the transcript other bots read.
pub(crate) async fn authors_in_chat(
    database: &Database,
    chat_id: i64,
) -> anyhow::Result<std::collections::HashMap<String, String>> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "select distinct b.id,b.name from messages m join bots b on b.id=m.bot_id where m.chat_id=$1",
    )
    .bind(chat_id)
    .fetch_all(database.pool())
    .await?;
    Ok(rows.into_iter().collect())
}

/// Queue the bots that still owe a reply to the message `run` answers first.
pub(crate) async fn queue_turns_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    chat_id: i64,
    run: &str,
    bots: &[String],
) -> anyhow::Result<()> {
    for bot in bots {
        sqlx::query("insert into chat_bot_turns(chat_id,bot_id,after_run_id) values($1,$2,$3)")
            .bind(chat_id)
            .bind(bot)
            .bind(run)
            .execute(&mut **tx.transaction_mut())
            .await?;
    }
    Ok(())
}

/// Turns that will never run because the run before them stopped, failed or was
/// interrupted. The person who stopped it does not want the next bot to start.
pub(crate) async fn drop_dead_turns(database: &Database) -> anyhow::Result<()> {
    sqlx::query("delete from chat_bot_turns where exists(select 1 from agent_runs r where r.id=after_run_id and r.lifecycle_status in ('failed','cancelled','interrupted'))")
        .execute(database.pool())
        .await?;
    Ok(())
}

/// The next bot turn of each chat whose previous run finished and which has no run going.
/// One row per chat: its oldest waiting turn. Returns (turn, chat, bot, after_run).
pub(crate) async fn ready_turns(
    database: &Database,
    after: i64,
    limit: i64,
) -> anyhow::Result<Vec<(i64, i64, String, String)>> {
    Ok(sqlx::query_as("select t.id,t.chat_id,t.bot_id,t.after_run_id from chat_bot_turns t join agent_runs r on r.id=t.after_run_id where t.id>$1 and r.lifecycle_status='completed' and t.id=(select min(o.id) from chat_bot_turns o where o.chat_id=t.chat_id) and not exists(select 1 from agent_runs a where a.chat_id=t.chat_id and a.parent_run_id is null and a.lifecycle_status in ('queued','running','cancelling')) order by t.id limit $2")
        .bind(after)
        .bind(limit)
        .fetch_all(database.pool())
        .await?)
}

/// The waiting turn of `bot` behind `previous` has started as `run`: it leaves the queue
/// and the turns behind it wait for `run`. False when no such turn is waiting.
pub(crate) async fn start_turn_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    chat_id: i64,
    bot_id: &str,
    previous: &str,
    run: &str,
) -> anyhow::Result<bool> {
    let turn: Option<i64> = sqlx::query_scalar("select id from chat_bot_turns where chat_id=$1 and bot_id=$2 and after_run_id=$3 order by id limit 1")
        .bind(chat_id)
        .bind(bot_id)
        .bind(previous)
        .fetch_optional(&mut **tx.transaction_mut())
        .await?;
    let Some(turn) = turn else { return Ok(false) };
    sqlx::query("update chat_bot_turns set after_run_id=$3 where chat_id=$1 and id>$2")
        .bind(chat_id)
        .bind(turn)
        .bind(run)
        .execute(&mut **tx.transaction_mut())
        .await?;
    sqlx::query("delete from chat_bot_turns where id=$1")
        .bind(turn)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(true)
}

/// A new message from the person replaces the replies still owed to the last one.
pub(crate) async fn clear_turns_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    chat_id: i64,
) -> anyhow::Result<()> {
    sqlx::query("delete from chat_bot_turns where chat_id=$1")
        .bind(chat_id)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

/// Give up one turn, for example because its bot can no longer take part.
pub(crate) async fn discard_turn(
    database: &Database,
    turn: i64,
    chat: i64,
    bot: &str,
    message: &str,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    let removed = sqlx::query("delete from chat_bot_turns where id=$1")
        .bind(turn)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
    if removed == 1 {
        super::conversations::save_message_in(
            &mut tx,
            &crate::conversations::StoredMessage {
                id: 0,
                chat_id: chat,
                role: "error".into(),
                content: message.into(),
                tool_name: None,
                tool_title: None,
                tool_target: None,
                tool_success: None,
                provider_payload_json: None,
                tool_presentation_json: None,
                bot_id: Some(bot.into()),
                attachments: Vec::new(),
                steered: false,
            },
        )
        .await?;
        // No run stream owns this notice. Tell connected chats to reread the transcript.
        for principal in super::conversations::sidebar::chat_viewers(&mut tx, &[chat]).await? {
            tx.publish(
                &principal,
                AppEvent::DataChanged {
                    domain: ChangeDomain::All,
                },
            );
        }
    }
    tx.commit().await
}

pub(crate) async fn chat_bot_ids_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    chat_id: i64,
) -> anyhow::Result<Vec<String>> {
    Ok(
        sqlx::query_scalar(
            "select bot_id from chat_bots where chat_id=$1 order by position,bot_id",
        )
        .bind(chat_id)
        .fetch_all(&mut **tx.transaction_mut())
        .await?,
    )
}

/// The folder a bot made for one project, with the identity recorded for it.
pub async fn copy_of(
    database: &Database,
    bot_id: &str,
    project_id: &str,
) -> anyhow::Result<Option<(String, String, String)>> {
    let query =
        "select path,device,inode from bot_project_copies where bot_id=$1 and project_id=$2";
    let pool = database.pool();
    Ok(sqlx::query_as(query)
        .bind(bot_id)
        .bind(project_id)
        .fetch_optional(pool)
        .await?)
}

/// Record or replace the folder a bot made for one project.
pub async fn save_copy(
    database: &Database,
    principal_id: &str,
    bot_id: &str,
    project_id: &str,
    (path, device, inode): (&str, &str, &str),
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    let query = "insert into bot_project_copies(bot_id,project_id,principal_id,path,device,inode) values($1,$2,$3,$4,$5,$6) on conflict(bot_id,project_id) do update set path=excluded.path,device=excluded.device,inode=excluded.inode";
    {
        let pool = &mut **tx.transaction_mut();
        sqlx::query(query)
            .bind(bot_id)
            .bind(project_id)
            .bind(principal_id)
            .bind(path)
            .bind(device)
            .bind(inode)
            .execute(pool)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

// Keep the sidebar catalog and opening a bot on the same solo-thread query.
macro_rules! newest_solo_thread {
    ($bot:literal, $principal:literal) => {
        concat!(
            "select chats.id from chats join chat_bots cb on cb.chat_id=chats.id join bots on bots.id=cb.bot_id where cb.bot_id=",
            $bot,
            " and bots.principal_id=",
            $principal,
            " and (select count(*) from chat_bots o where o.chat_id=chats.id)=1 and not exists(select 1 from task_executions t where t.chat_id=chats.id) and not exists(select 1 from connector_conversations c where c.chat_id=chats.id) order by chats.updated_at desc, chats.id desc limit 1"
        )
    };
}
pub(super) use newest_solo_thread;

/// Reopen conversational history, not an independently executing task.
pub async fn newest_chat(
    database: &Database,
    principal_id: &str,
    bot_id: &str,
) -> anyhow::Result<Option<i64>> {
    // Only chats this bot has to itself: a group chat is not the bot's own thread.
    let query = newest_solo_thread!("$1", "$2");
    {
        let pool = database.pool();
        Ok(sqlx::query_scalar(query)
            .bind(bot_id)
            .bind(principal_id)
            .fetch_optional(pool)
            .await?)
    }
}

/// The bot's newest chat in one registered project folder.
pub async fn newest_project_chat(
    database: &Database,
    principal_id: &str,
    bot_id: &str,
    directory_id: &str,
) -> anyhow::Result<Option<i64>> {
    let query = "select chats.id from chats join chat_bots cb on cb.chat_id=chats.id join bots on bots.id=cb.bot_id join project_directories d on d.project_id=chats.project_id and d.principal_id=bots.principal_id where cb.bot_id=$1 and bots.principal_id=$2 and d.directory_id=$3 order by chats.updated_at desc, chats.id desc limit 1";
    let pool = database.pool();
    Ok(sqlx::query_scalar(query)
        .bind(bot_id)
        .bind(principal_id)
        .bind(directory_id)
        .fetch_optional(pool)
        .await?)
}

/// Container runs can write every granted copy, not just their workspace.
pub async fn has_active_run(
    database: &Database,
    bot_id: &str,
    directory_id: &str,
) -> anyhow::Result<bool> {
    let query = "select exists(select 1 from agent_runs where lifecycle_status not in ('completed','failed','cancelled','interrupted') and json_extract(request_json,'$.bot_id')=$1 and (json_extract(request_json,'$.workspace_id')=$2 or json_extract(request_json,'$.engine.kind')='container'))";
    let pool = database.pool();
    Ok(sqlx::query_scalar(query)
        .bind(bot_id)
        .bind(directory_id)
        .fetch_one(pool)
        .await?)
}

/// The engine a bot has saved, read inside the caller's transaction so admission
/// can compare it with the engine a run was prepared with.
pub(crate) async fn engine_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal_id: &str,
    bot_id: &str,
) -> anyhow::Result<Option<EngineConfig>> {
    let stored: Option<String> =
        sqlx::query_scalar("select engine from bots where principal_id=$1 and id=$2")
            .bind(principal_id)
            .bind(bot_id)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    stored
        .map(|json| serde_json::from_str(&json).context("Bot engine setting is unreadable."))
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::db::migrations::canonical::migrate;
    use kanto_contracts::bots::{NewBot, ProjectGrant, SecretGrant};

    async fn database() -> Database {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        migrate(&database).await.unwrap();
        sqlx::query("insert into chats(id,title) values(7,'Fixture')")
            .execute(database.pool())
            .await
            .unwrap();
        database
    }

    fn bot(id: &str) -> Bot {
        Bot {
            memory: kanto_contracts::memory::MemoryLayers::BOTH,
            id: id.into(),
            name: "Fixture".into(),
            icon: String::new(),
            avatar_seed: String::new(),
            instructions: String::new(),
            agent_id: "agent".into(),
            model_selection: None,
            provider: String::new(),
            model: String::new(),
            thinking_variant: kanto_contracts::providers::ThinkingVariant::None
                .label()
                .into(),
            engine: EngineConfig::Host,
            ask_first: vec![kanto_contracts::bots::BotScope::Commands],
            tag: None,
            browser: false,
            secrets: Vec::new(),

            projects: BotProjects::default(),
            revision: 1,
            created_at: 1,
        }
    }

    #[tokio::test]
    async fn sidebar_binding_signals_wait_for_commit_and_skip_unchanged_bindings() {
        let database = database().await;
        insert(&database, "owner", &bot("bot_a")).await.unwrap();
        let mut events = database.signals().subscribe();
        let mut tx = database.write_transaction().await.unwrap();
        assert!(bind_in(&mut tx, "owner", 7, "bot_a").await.unwrap());
        assert!(events.try_recv().is_err());
        tx.rollback().await.unwrap();
        assert!(events.try_recv().is_err());
        assert!(for_chat(&database, 7).await.unwrap().is_none());
        let mut tx = database.write_transaction().await.unwrap();
        assert!(bind_in(&mut tx, "owner", 7, "bot_a").await.unwrap());
        assert!(bind_in(&mut tx, "owner", 7, "bot_a").await.unwrap());
        tx.commit().await.unwrap();
        let event = events.try_recv().unwrap();
        assert_eq!(event.principal, "owner");
        assert_eq!(
            event.event,
            AppEvent::DataChanged {
                domain: ChangeDomain::Sidebar
            }
        );
        assert!(set_chat_bot(&database, "owner", 7, "bot_a").await.unwrap());
        assert!(!set_chat_bot(&database, "other", 7, "bot_a").await.unwrap());
        assert!(events.try_recv().is_err());
    }

    #[tokio::test]
    async fn bot_reads_and_writes_are_principal_scoped() {
        let database = database().await;
        insert(&database, "owner", &bot("bot_a")).await.unwrap();
        insert(&database, "other", &bot("bot_b")).await.unwrap();
        assert!(by_id(&database, "owner", "bot_b").await.unwrap().is_none());
        assert_eq!(list(&database, "owner").await.unwrap().len(), 1);
        let mut request = UpdateBot {
            id: "bot_b".into(),
            expected_revision: 1,
            draft: NewBot {
                name: "Renamed".into(),
                icon: "agent".into(),
                agent_id: "agent".into(),
                ..Default::default()
            },
        };
        assert!(update(&database, "owner", &request)
            .await
            .unwrap()
            .is_none());
        assert_eq!(
            by_id(&database, "other", "bot_b").await.unwrap(),
            Some(bot("bot_b"))
        );
        request.id = "bot_a".into();
        let saved = update(&database, "owner", &request).await.unwrap().unwrap();
        assert_eq!(saved.revision, 2);
        assert_eq!(saved.name, "Renamed");
        assert!(update(&database, "owner", &request)
            .await
            .unwrap()
            .is_none());
        assert_eq!(
            by_id(&database, "owner", "bot_a").await.unwrap(),
            Some(saved)
        );
    }

    #[tokio::test]
    async fn project_grants_round_trip_through_the_bot_row() {
        let database = database().await;
        let grants = BotProjects::chosen(vec![ProjectGrant::new("proj".into())]);
        let mut granted = bot("bot_a");
        granted.projects = grants.clone();
        granted.tag = Some("Research".into());
        granted.browser = true;
        granted.engine = EngineConfig::container();
        insert(&database, "owner", &granted).await.unwrap();
        sqlx::query("update bots set icon='agent' where id='bot_a'")
            .execute(database.pool())
            .await
            .unwrap();
        let loaded = by_id(&database, "owner", "bot_a").await.unwrap().unwrap();
        assert_eq!(loaded.projects, grants);
        assert_eq!(loaded.tag, granted.tag);
        assert!(loaded.browser);
        assert_eq!(loaded.engine, granted.engine);
        assert!(loaded.icon.is_empty(), "a stored glyph is not a picture");
        let request = UpdateBot {
            id: "bot_a".into(),
            expected_revision: 1,
            draft: NewBot {
                name: "Fixture".into(),
                icon: "agent".into(),
                agent_id: "agent".into(),
                memory: Some(kanto_contracts::memory::MemoryLayers::OFF),
                projects: BotProjects {
                    rows: grants.rows.clone(),
                    any_project: true,
                },
                ..Default::default()
            },
        };
        let saved = update(&database, "owner", &request).await.unwrap().unwrap();
        assert!(saved.projects.any_project);
        assert_eq!(saved.projects.rows, grants.rows);
        assert_eq!(saved.memory, kanto_contracts::memory::MemoryLayers::OFF);
        let reread = &list(&database, "owner").await.unwrap()[0];
        assert_eq!(reread.projects, saved.projects);
        assert_eq!(reread.memory, saved.memory);
    }

    #[tokio::test]
    async fn deletion_modes_only_remove_projects_attributed_to_the_owned_bot() {
        use kanto_contracts::bots::BotProjectDeletion::{DeleteProjects, KeepProjects};
        let db = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::migrations::canonical::migrate(&db)
            .await
            .unwrap();
        crate::storage::db::test_support::seed_user(&db, "owner").await;
        crate::storage::db::test_support::seed_user(&db, "other").await;
        for id in ["keep", "remove"] {
            insert(&db, "owner", &bot(id)).await.unwrap();
        }
        sqlx::raw_sql(
            "insert into projects(id,title) values(1,'Keep'),(2,'Remove'),(3,'Person'),(4,'Foreign');
             insert into project_owners values(1,'owner'),(2,'owner'),(3,'owner'),(4,'other');
             insert into workspaces(id,principal_id,label,path,device,inode)
               values('one','owner','Keep','/tmp/one','1','1'),
                     ('two','owner','Remove','/tmp/two','1','2'),
                     ('three','owner','Person','/tmp/three','1','3'),
                     ('four','other','Foreign','/tmp/four','1','4');
             insert into project_directories(principal_id,project_id,directory_id)
               values('owner',1,'one'),('owner',2,'two'),('owner',3,'three'),('other',4,'four');
             insert into chats(id,title,project_id) values(7,'Bot',null),(8,'Destination',2);
             insert into workspace_selections(principal_id,workspace_id) values('owner','two');
             update projects set made_by='remove' where id=4;",
        ).execute(db.pool()).await.unwrap();
        let mut tx = db.write_transaction().await.unwrap();
        for (project, id) in [(1, "keep"), (2, "remove")] {
            let snapshot =
                serde_json::json!({"execution_principal":"owner","bot_id":id}).to_string();
            super::super::runs::chat_admission::insert_run(&mut tx, id, 7, &snapshot)
                .await
                .unwrap();
            super::super::projects::set_created_by_run(&mut tx, project, "owner", id)
                .await
                .unwrap();
        }
        tx.commit().await.unwrap();

        assert_eq!(
            belongings(&db, "owner", "remove")
                .await
                .unwrap()
                .unwrap()
                .projects,
            1
        );
        let projects = crate::projects::Projects::new(db.clone());
        let owner = crate::bots::grants::principal_of(&db, "owner")
            .await
            .unwrap();
        let foreign = crate::bots::grants::principal_of(&db, "other")
            .await
            .unwrap();
        let mut made = by_id(&db, "owner", "remove").await.unwrap().unwrap();
        assert!(!made.projects.reaches("two"), "no saved grant");
        let available = crate::bots::grants::reachable(&projects, &owner, &made)
            .await
            .unwrap();
        assert_eq!(available.len(), 1);
        assert_eq!(available[0].0.id, "two");
        assert!(available[0].1);
        made.projects =
            BotProjects::chosen(vec![kanto_contracts::bots::ProjectGrant::new("two".into())]);
        assert_eq!(
            crate::bots::grants::ensure_granted(&db, &owner, &made, "two")
                .await
                .unwrap(),
            true
        );
        assert!(crate::bots::grants::reachable(&projects, &foreign, &made)
            .await
            .unwrap()
            .is_empty());
        assert!(!delete(&db, "other", "remove", DeleteProjects)
            .await
            .unwrap());
        assert!(delete(&db, "owner", "keep", KeepProjects).await.unwrap());
        assert!(delete(&db, "owner", "remove", DeleteProjects)
            .await
            .unwrap());
        let remaining = super::super::projects::list_authorized(&db, "owner")
            .await
            .unwrap();
        assert!(remaining
            .iter()
            .any(|p| p.id == 1 && p.made_by.as_deref() == Some("keep")));
        assert!(remaining.iter().any(|p| p.id == 3 && p.made_by.is_none()));
        assert!(!remaining.iter().any(|p| p.id == 2));
        assert_eq!(
            super::super::projects::selected_workspace(&db, "owner")
                .await
                .unwrap(),
            None
        );
        let retained: (i64, i64) = sqlx::query_as(
            "select (select project_id from chats where id=8),(select forgotten from projects where id=4)"
        ).fetch_one(db.pool()).await.unwrap();
        assert_eq!(retained, (2, 0));
    }

    #[tokio::test]
    async fn deleting_a_bot_retires_only_its_own_schedules_and_channels_by_id() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::migrations::canonical::migrate(&database)
            .await
            .unwrap();
        sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('owner','owner','admin',1,1,1) on conflict(id) do nothing")
            .execute(database.pool()).await.unwrap();
        // Same name: attaching and deleting must use the durable id instead.
        for id in ["bot_a", "bot_b"] {
            let mut saved = bot(id);
            saved.name = "Research".into();
            insert(&database, "owner", &saved).await.unwrap();
            sqlx::query("insert into prompt_schedules(id,principal_id,revision,definition_json,paused,created_at,updated_at) values($1,'owner',1,$2,0,1,1)")
                .bind(id).bind(serde_json::json!({"bot_id":id}).to_string())
                .execute(database.pool()).await.unwrap();
            let draft = serde_json::json!({
                "service":"telegram", "label":"Research", "bot_id":id,
                "access":{"destinations":[],"sender_ids":[],"actions":[],"response_mode":"mention_or_direct"}
            });
            sqlx::query(r#"insert into connector_connections(id,principal_id,revision,bot_id,service,definition,credential_refs,active) values($1,'owner',1,$1,'telegram',$2,'{"bot":"secret","app":null}',1)"#)
                .bind(id).bind(draft.to_string()).execute(database.pool()).await.unwrap();
            sqlx::query("insert into connector_bot_bindings(bot_id,principal_id,revision,connection_id) values($1,'owner',1,$1)")
                .bind(id).execute(database.pool()).await.unwrap();
        }
        sqlx::query("update bots set name='Renamed' where id='bot_a'")
            .execute(database.pool())
            .await
            .unwrap();
        let expected = BotBelongings {
            projects: 0,
            schedules: 1,
            channels: 1,
            secrets: 0,
        };
        assert_eq!(
            belongings(&database, "owner", "bot_a").await.unwrap(),
            Some(expected)
        );
        assert_eq!(belongings(&database, "other", "bot_a").await.unwrap(), None);
        assert!(!delete(&database, "other", "bot_a", Default::default())
            .await
            .unwrap());
        assert!(delete(&database, "owner", "bot_a", Default::default())
            .await
            .unwrap());
        assert_eq!(belongings(&database, "owner", "bot_a").await.unwrap(), None);
        assert_eq!(
            belongings(&database, "owner", "bot_b").await.unwrap(),
            Some(expected)
        );
        let retired: bool =
            sqlx::query_scalar("select retired from prompt_schedules where id='bot_a'")
                .fetch_one(database.pool())
                .await
                .unwrap();
        assert!(retired);
        let channel: (String, bool, Option<String>) = sqlx::query_as(
            "select c.status,c.active,b.connection_id from connector_connections c join connector_bot_bindings b on b.bot_id=c.bot_id where c.id='bot_a'",
        ).fetch_one(database.pool()).await.unwrap();
        assert_eq!(channel, ("retired".into(), false, None));
    }

    #[tokio::test]
    async fn deleting_a_bot_unbinds_its_threads_and_drops_its_prompt_stack() {
        let database = database().await;
        insert(&database, "owner", &bot("bot_a")).await.unwrap();
        assert!(set_chat_bot(&database, "owner", 7, "bot_a").await.unwrap());
        let mut cfg = super::super::configuration::load_configuration(&database)
            .await
            .unwrap();
        cfg.preferences.prompts.bots.insert(
            "bot_a".into(),
            kanto_contracts::prompts::PromptStack {
                blocks: Vec::new(),
                remind_every: 5,
            },
        );
        super::super::configuration::save(&database, 2, &serde_json::to_string(&cfg).unwrap(), 1)
            .await
            .unwrap();

        assert!(
            !delete(&database, "not-the-owner", "bot_a", Default::default())
                .await
                .unwrap()
        );
        assert_eq!(
            super::super::configuration::load_configuration(&database)
                .await
                .unwrap()
                .preferences
                .prompts
                .bots["bot_a"]
                .remind_every,
            5
        );
        assert!(delete(&database, "owner", "bot_a", Default::default())
            .await
            .unwrap());
        let saved = super::super::configuration::load_configuration(&database)
            .await
            .unwrap();
        assert!(saved.preferences.prompts.bots.is_empty());
        assert_eq!(saved.revision, 3);
        let pool = database.sqlite_pool().expect("sqlite fixture");
        let bound: i64 = sqlx::query_scalar("select count(*) from chat_bots where chat_id=7")
            .fetch_one(pool)
            .await
            .unwrap();
        assert_eq!(bound, 0);
    }

    #[tokio::test]
    async fn thread_binding_rejects_a_foreign_or_conflicting_bot() {
        let database = database().await;
        insert(&database, "owner", &bot("bot_a")).await.unwrap();
        insert(&database, "other", &bot("bot_b")).await.unwrap();
        assert!(!set_chat_bot(&database, "owner", 7, "bot_b").await.unwrap());
        assert!(set_chat_bot(&database, "owner", 7, "bot_a").await.unwrap());
        assert_eq!(for_chat(&database, 7).await.unwrap().unwrap().id, "bot_a");
        assert!(!set_chat_bot(&database, "other", 7, "bot_b").await.unwrap());
    }

    #[tokio::test]
    async fn secret_id_grants_round_trip_through_insert_and_update() {
        let database = database().await;
        crate::storage::db::test_support::seed_user(&database, "owner").await;
        let mut saved = bot("bot_s");
        for id in ["github-id", "npm-id"] {
            sqlx::query(
                "insert into named_secrets(id,principal_id,revision,definition,updated_at)
                values($1,'owner',1,'{\"owner\":{\"kind\":\"you\"}}',1)",
            )
            .bind(id)
            .execute(database.pool())
            .await
            .unwrap();
        }
        saved.secrets = vec![SecretGrant {
            id: "github-id".into(),
        }];
        insert(&database, "owner", &saved).await.unwrap();
        assert_eq!(
            by_id(&database, "owner", "bot_s")
                .await
                .unwrap()
                .unwrap()
                .secrets,
            [SecretGrant {
                id: "github-id".into()
            }]
        );
        let request = UpdateBot {
            id: "bot_s".into(),
            expected_revision: 1,
            draft: NewBot {
                name: "Renamed".into(),
                icon: "agent".into(),
                agent_id: "agent".into(),
                secrets: vec![SecretGrant {
                    id: "npm-id".into(),
                }],
                ..Default::default()
            },
        };
        let updated = update(&database, "owner", &request).await.unwrap().unwrap();
        assert_eq!(
            updated.secrets,
            [SecretGrant {
                id: "npm-id".into()
            }]
        );
    }
}

pub(crate) async fn count_agent_bots_in(
    tx: &mut Transaction<'_>,
    agent: &str,
) -> anyhow::Result<u64> {
    let count: i64 = sqlx::query_scalar("select count(*) from bots where agent_id=$1")
        .bind(agent)
        .fetch_one(&mut **tx.transaction_mut())
        .await?;
    Ok(u64::try_from(count)?)
}

pub(crate) async fn move_agent_bots_in(
    tx: &mut Transaction<'_>,
    removed: &str,
    successor: Option<&str>,
) -> anyhow::Result<()> {
    let Some(successor) = successor else {
        anyhow::ensure!(
            count_agent_bots_in(tx, removed).await? == 0,
            crate::configuration::service::Failure::NoAgentSuccessor
        );
        return Ok(());
    };
    let owners: Vec<String> = sqlx::query_scalar(
        "update bots set agent_id=$2,revision=revision+1 where agent_id=$1 returning principal_id",
    )
    .bind(removed)
    .bind(successor)
    .fetch_all(&mut **tx.transaction_mut())
    .await?;
    for owner in owners
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>()
    {
        tx.publish(
            &owner,
            AppEvent::DataChanged {
                domain: ChangeDomain::Sidebar,
            },
        );
    }
    Ok(())
}

async fn fill_effort_in(
    tx: &mut Transaction<'_>,
    owner: &str,
    selection: Option<&kanto_contracts::providers::pools::ModelSelection>,
    provider: &str,
    model: &str,
    effort: &mut String,
) -> anyhow::Result<()> {
    if effort.trim().is_empty() || effort.trim().eq_ignore_ascii_case("default") {
        *effort =
            crate::configuration::service::base_effort(tx, Some(owner), selection, provider, model)
                .await?
                .label()
                .to_owned();
    }
    Ok(())
}

pub(crate) async fn upgrade_efforts_in(tx: &mut Transaction<'_>) -> anyhow::Result<()> {
    let rows: Vec<(String, String, String, String, Option<String>)> =
        sqlx::query_as("select id,principal_id,provider,model,model_selection from bots where lower(trim(thinking_variant)) in ('','default')")
            .fetch_all(&mut **tx.transaction_mut()).await?;
    for (id, owner, provider, model, selection) in rows {
        let selection = selection
            .as_deref()
            .and_then(|value| serde_json::from_str(value).ok());
        let mut effort = String::new();
        fill_effort_in(
            tx,
            &owner,
            selection.as_ref(),
            &provider,
            &model,
            &mut effort,
        )
        .await?;
        sqlx::query("update bots set thinking_variant=$2,revision=revision+1 where id=$1")
            .bind(id)
            .bind(effort)
            .execute(&mut **tx.transaction_mut())
            .await?;
    }
    Ok(())
}
