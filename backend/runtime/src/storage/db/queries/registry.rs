//! Agent profiles and task notes. Agent rows feed the machine configuration.
use crate::storage::{db::Database, unix_timestamp};
use kanto_contracts::configuration::StoredAgent;
use kanto_contracts::conversations::sessions::StoredProject;

#[cfg(test)]
mod tests;

pub(crate) fn reviewer_agent() -> StoredAgent {
    StoredAgent {
        id: kanto_contracts::configuration::REVIEWER_AGENT_ID.into(),
        name: "Reviewer".into(),
        is_main_agent: false,
        is_subagent: false,
        description: String::new(),
        icon: "◇".into(),
        provider: kanto_contracts::providers::inventory::default_provider()
            .id
            .to_owned(),
        model: String::new(),
        default_thinking_variant: kanto_contracts::providers::ThinkingVariant::Default
            .label()
            .into(),
        prompt: String::new(),
        tools: Some(Vec::new()),
        tail: None,
        model_selection: None,
    }
}

pub async fn has_agents(database: &Database) -> anyhow::Result<bool> {
    let query = "select exists(select 1 from agents)";
    Ok({
        let pool = database.pool();
        sqlx::query_scalar(query).fetch_one(pool).await?
    })
}

pub async fn list_agents(database: &Database) -> anyhow::Result<Vec<StoredAgent>> {
    let query = "select a.id,a.name,a.is_main_agent,a.is_subagent,a.description,a.icon,a.provider,a.model,a.default_thinking_variant,a.prompt,t.tools_json from agents a left join agent_tools t on t.agent_id=a.id order by a.sort_order,a.id";
    type AgentRow = (
        String,
        String,
        bool,
        bool,
        String,
        String,
        String,
        String,
        String,
        String,
        Option<String>,
    );
    let rows: Vec<AgentRow> = {
        let pool = database.pool();
        sqlx::query_as(query).fetch_all(pool).await?
    };
    rows.into_iter()
        .map(
            |(
                id,
                name,
                is_main_agent,
                is_subagent,
                description,
                icon,
                provider,
                model,
                default_thinking_variant,
                prompt,
                tools_json,
            )|
             -> anyhow::Result<StoredAgent> {
                Ok(StoredAgent {
                    tools: tools_json
                        .map(|json| serde_json::from_str(&json))
                        .transpose()?,
                    id,
                    name,
                    is_main_agent,
                    is_subagent,
                    description,
                    icon,
                    provider,
                    model,
                    default_thinking_variant,
                    prompt,
                    tail: None,
                    model_selection: None,
                })
            },
        )
        .collect()
}

/// Fresh databases create this table before the default agent is saved; installed
/// databases get it on every open. Its own table keeps installed `agents` rows
/// untouched. No row means every tool; a row holds the saved JSON list.
pub async fn migrate_agent_tools(database: &Database) -> anyhow::Result<()> {
    sqlx::query("create table if not exists agent_tools(agent_id text primary key references agents(id) on delete cascade,tools_json text not null)")
        .execute(database.pool())
        .await?;
    Ok(())
}

/// Upsert by id. `sort_order` keeps its existing value, or appends after the
/// current maximum, so rewriting an agent never reshuffles the list.
pub async fn save_agent(database: &Database, agent: &StoredAgent) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    save_agent_in(&mut tx, agent).await?;
    tx.commit().await
}

async fn save_agent_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    agent: &StoredAgent,
) -> anyhow::Result<()> {
    let query = "insert into agents(id,name,is_main_agent,is_subagent,description,icon,provider,model,default_thinking_variant,prompt,sort_order,updated_at) values($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,coalesce((select sort_order from agents where id=$1),(select coalesce(max(sort_order),-1)+1 from agents)),$11) on conflict(id) do update set name=excluded.name,is_main_agent=excluded.is_main_agent,is_subagent=excluded.is_subagent,description=excluded.description,icon=excluded.icon,provider=excluded.provider,model=excluded.model,default_thinking_variant=excluded.default_thinking_variant,prompt=excluded.prompt,updated_at=excluded.updated_at";
    let now = unix_timestamp()?.to_string();
    sqlx::query(query)
        .bind(&agent.id)
        .bind(&agent.name)
        .bind(agent.is_main_agent)
        .bind(agent.is_subagent)
        .bind(&agent.description)
        .bind(&agent.icon)
        .bind(&agent.provider)
        .bind(&agent.model)
        .bind(&agent.default_thinking_variant)
        .bind(&agent.prompt)
        .bind(&now)
        .execute(&mut **tx.transaction_mut())
        .await?;
    // The tool list is saved with its profile, so both writes commit together.
    match &agent.tools {
        Some(tools) => {
            sqlx::query("insert into agent_tools(agent_id,tools_json) values($1,$2) on conflict(agent_id) do update set tools_json=excluded.tools_json")
                .bind(&agent.id)
                .bind(serde_json::to_string(tools)?)
                .execute(&mut **tx.transaction_mut())
                .await?;
        }
        None => {
            sqlx::query("delete from agent_tools where agent_id=$1")
                .bind(&agent.id)
                .execute(&mut **tx.transaction_mut())
                .await?;
        }
    }
    Ok(())
}

/// Newest-first task notes for the sidebar.
pub async fn list_sidebar(database: &Database, table: &str) -> anyhow::Result<Vec<StoredProject>> {
    let query = match table {
        "tasks" => "select id,title,location from tasks where not exists(select 1 from task_executions e where e.task_id=tasks.id) order by updated_at desc,id desc limit 100",
        _ => anyhow::bail!("invalid sidebar table"),
    };
    let rows: Vec<(i64, String, Option<String>)> = {
        let pool = database.pool();
        sqlx::query_as(query).fetch_all(pool).await?
    };
    Ok(rows
        .into_iter()
        .map(|(id, title, location)| StoredProject {
            made_by: None,
            id,
            title,
            location,
        })
        .collect())
}

/// Insert a task note; the registry service owns title cleaning.
pub(crate) async fn create_sidebar_item(
    database: &Database,
    table: &str,
    title: &str,
    location: Option<&str>,
) -> anyhow::Result<i64> {
    let mut tx = database.write_transaction().await?;
    let id = create_sidebar_item_in(&mut tx, table, title, location).await?;
    tx.commit().await?;
    Ok(id)
}

pub(crate) async fn create_sidebar_item_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    table: &str,
    title: &str,
    location: Option<&str>,
) -> anyhow::Result<i64> {
    let query = match table {
        "tasks" => "insert into tasks(title,location) values($1,$2)",
        _ => anyhow::bail!("invalid sidebar table"),
    };
    Ok(sqlx::query(query)
        .bind(title)
        .bind(location)
        .execute(&mut **tx.transaction_mut())
        .await?
        .last_insert_rowid())
}

pub async fn migrate_app_metadata(database: &Database) -> anyhow::Result<()> {
    let applied = {
        let pool = database.pool();
        sqlx::query_scalar::<_, bool>(
            "select exists(select 1 from canonical_schema_migrations where version=3)",
        )
        .fetch_one(pool)
        .await?
    };
    let statements: &[&str] = {
        let _ = database.pool();
        &[
            "create table if not exists tasks (id integer primary key autoincrement,title text not null,location text,created_at text not null default current_timestamp,updated_at text not null default current_timestamp)",
            "create table if not exists agents (id text primary key,name text not null,is_main_agent integer not null default 1,is_subagent integer not null default 0,description text not null,icon text not null,provider text not null,model text not null,default_thinking_variant text not null,prompt text not null default '',sort_order integer not null default 0,created_at text not null default current_timestamp,updated_at text not null default current_timestamp)",
        ]
    };
    for &statement in statements {
        {
            let pool = database.pool();
            sqlx::query(statement).execute(pool).await?;
        }
    }
    let mut tx = database.write_transaction().await?;
    for (column, statement) in [
        (
            "is_main_agent",
            "alter table agents add column is_main_agent integer not null default 1",
        ),
        (
            "is_subagent",
            "alter table agents add column is_subagent integer not null default 0",
        ),
    ] {
        crate::storage::db::migrations::bookkeeping::add_column(
            &mut tx, "agents", column, statement,
        )
        .await?;
    }
    tx.commit().await?;
    // A saved configuration may intentionally contain no agents. Only repair
    // interrupted seeding before that authoritative document was imported.
    if applied {
        let has_configuration_table: bool = sqlx::query_scalar("select exists(select 1 from sqlite_master where type='table' and name='machine_configuration')")
            .fetch_one(database.pool()).await?;
        if has_agents(database).await?
            || (has_configuration_table && super::configuration::exists(database).await?)
        {
            return Ok(());
        }
    }
    // save_agent below writes the tool list table, so it must exist first.
    migrate_agent_tools(database).await?;
    let provider = kanto_contracts::providers::inventory::default_provider();
    // No account has been selected during seeding. Leave the model unselected
    // rather than copying an unscoped legacy provider snapshot.
    let agent = StoredAgent {
        tools: None,
        id: kanto_contracts::configuration::SISYPHUS_AGENT_ID.into(),
        name: "Sisyphus".into(),
        is_main_agent: true,
        is_subagent: true,
        description: "Primary coding agent for implementation, review, and delegated work.".into(),
        icon: "◆".into(),
        provider: provider.id.to_owned(),
        model: String::new(),
        default_thinking_variant: kanto_contracts::providers::ThinkingVariant::Default
            .label()
            .into(),
        prompt: String::new(),
        tail: None,
        model_selection: None,
    };
    let mut tx = database.write_transaction().await?;
    let has_agents: bool = sqlx::query_scalar("select exists(select 1 from agents)")
        .fetch_one(&mut **tx.transaction_mut())
        .await?;
    if !has_agents {
        save_agent_in(&mut tx, &agent).await?;
    }
    sqlx::query("insert or ignore into canonical_schema_migrations values(3,'app_metadata',$1)")
        .bind(crate::storage::unix_timestamp()? as i64)
        .execute(&mut **tx.transaction_mut())
        .await?;
    tx.commit().await
}

// Temporary conversation-storage facade for the chat-mutating methods.
