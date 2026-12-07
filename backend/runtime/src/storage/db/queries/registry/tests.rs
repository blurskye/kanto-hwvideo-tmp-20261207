use super::*;

async fn database() -> Database {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    let pool = database.sqlite_pool().expect("sqlite fixture");
    for statement in [
        "create table if not exists tasks (id integer primary key autoincrement,title text not null,location text,created_at text not null default current_timestamp,updated_at text not null default current_timestamp)",
        "create table if not exists agents (id text primary key,name text not null,is_main_agent integer not null default 1,is_subagent integer not null default 0,description text not null,icon text not null,provider text not null,model text not null,default_thinking_variant text not null,prompt text not null default '',sort_order integer not null default 0,created_at text not null default current_timestamp,updated_at text not null default current_timestamp)",
    ] {
        sqlx::query(statement).execute(pool).await.unwrap();
    }
    migrate_agent_tools(&database).await.unwrap();
    sqlx::query("create table canonical_schema_migrations(version integer primary key,name text not null,applied_at bigint not null)").execute(pool).await.unwrap();
    crate::tasks::migrate(&database).await.unwrap();
    database
}

fn agent(id: &str, main: bool, subagent: bool) -> StoredAgent {
    StoredAgent {
        tools: None,
        id: id.into(),
        name: format!("Agent {id}"),
        is_main_agent: main,
        is_subagent: subagent,
        description: "Fixture agent".into(),
        icon: "◆".into(),
        provider: "openai".into(),
        model: "gpt".into(),
        default_thinking_variant: "default".into(),
        prompt: "Be useful.".into(),
        tail: None,
        model_selection: None,
    }
}

#[tokio::test]
async fn agents_round_trip_every_column_in_sort_order() {
    let database = database().await;
    assert!(!has_agents(&database).await.unwrap());
    save_agent(&database, &agent("second", false, true))
        .await
        .unwrap();
    save_agent(&database, &agent("first", true, false))
        .await
        .unwrap();
    assert!(has_agents(&database).await.unwrap());
    let agents = list_agents(&database).await.unwrap();
    assert_eq!(
        agents.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
        ["second", "first"],
        "insertion order is sort order"
    );
    assert_eq!(
        (agents[1].is_main_agent, agents[1].is_subagent),
        (true, false)
    );
    assert_eq!(
        (agents[0].is_main_agent, agents[0].is_subagent),
        (false, true)
    );
    assert_eq!(agents[0].prompt, "Be useful.");
    assert_eq!(agents[0].tail, None);
}

#[tokio::test]
async fn saving_an_existing_agent_updates_in_place_without_reshuffling() {
    let database = database().await;
    save_agent(&database, &agent("first", true, false))
        .await
        .unwrap();
    save_agent(&database, &agent("second", false, true))
        .await
        .unwrap();
    let mut updated = agent("first", false, true);
    updated.name = "Renamed".into();
    updated.prompt = String::new();
    save_agent(&database, &updated).await.unwrap();
    let agents = list_agents(&database).await.unwrap();
    assert_eq!(agents.len(), 2);
    assert_eq!(agents[0].id, "first");
    assert_eq!(agents[0].name, "Renamed");
    assert_eq!(agents[0].prompt, "");
    assert_eq!(
        (agents[0].is_main_agent, agents[0].is_subagent),
        (false, true)
    );
    let pool = database.sqlite_pool().expect("sqlite fixture");
    let order: Vec<(String, i64)> =
        sqlx::query_as("select id,sort_order from agents order by sort_order,id")
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(order, [("first".into(), 0), ("second".into(), 1)]);
}

#[tokio::test]
async fn task_notes_are_listed_newest_first() {
    let database = database().await;
    let first = create_sidebar_item(&database, "tasks", "First", None)
        .await
        .unwrap();
    let second = create_sidebar_item(&database, "tasks", "Second", Some("/tmp/second"))
        .await
        .unwrap();
    let tasks = list_sidebar(&database, "tasks").await.unwrap();
    assert_eq!(
        tasks.iter().map(|t| t.id).collect::<Vec<_>>(),
        [second, first]
    );
    assert_eq!(tasks[0].location.as_deref(), Some("/tmp/second"));
    assert!(list_sidebar(&database, "projects").await.is_err());
    assert!(create_sidebar_item(&database, "projects", "No", None)
        .await
        .is_err());
}

#[tokio::test]
async fn interrupted_seed_is_repaired_before_configuration_import() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    crate::storage::db::migrations::canonical::migrate(&database)
        .await
        .unwrap();
    sqlx::query("delete from machine_configuration")
        .execute(database.pool())
        .await
        .unwrap();
    sqlx::query("delete from agents")
        .execute(database.pool())
        .await
        .unwrap();
    migrate_app_metadata(&database).await.unwrap();
    crate::configuration::service::migrate(&database)
        .await
        .unwrap();
    assert_eq!(
        super::super::configuration::load_configuration(&database)
            .await
            .unwrap()
            .agents
            .into_iter()
            .map(|agent| agent.id)
            .collect::<Vec<_>>(),
        [
            kanto_contracts::configuration::SISYPHUS_AGENT_ID,
            kanto_contracts::configuration::REVIEWER_AGENT_ID
        ]
    );
    // A deliberately saved empty document must not cause legacy reseeding.
    sqlx::query("delete from agents")
        .execute(database.pool())
        .await
        .unwrap();
    migrate_app_metadata(&database).await.unwrap();
    assert!(!has_agents(&database).await.unwrap());
}
