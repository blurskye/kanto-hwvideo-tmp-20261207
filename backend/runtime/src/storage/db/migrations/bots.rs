//! Bot identity and thread schema. Installed records gain a revision in place.
use super::bookkeeping::{add_column, applied_in, drop_column, has_column, has_table};
use crate::storage::db::{migrations, Database};

const VERSION: i64 = 71015101;
const NAME: &str = "bot_revisions";

pub async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    sqlx::query("create table if not exists bots (id text primary key, principal_id text not null, name text not null, icon text not null, instructions text not null default '', agent_id text not null, provider text not null default '', model text not null default '', thinking_variant text not null default '', engine text not null default '{\"kind\":\"host\"}', ask_first text not null default '[]', created_at integer not null, revision integer not null default 1 check(revision>0), secrets text not null default '[]', avatar_seed text not null default '')")
        .execute(&mut **tx.transaction_mut()).await?;
    sqlx::query("create index if not exists bots_principal_idx on bots(principal_id, created_at)")
        .execute(&mut **tx.transaction_mut())
        .await?;
    add_column(
        &mut tx,
        "bots",
        "engine",
        "alter table bots add column engine text not null default '{\"kind\":\"host\"}'",
    )
    .await?;
    add_column(
        &mut tx,
        "bots",
        "ask_first",
        "alter table bots add column ask_first text not null default '[]'",
    )
    .await?;
    // Each copy a bot made, with the folder identity its runs are checked against.
    sqlx::query("create table if not exists bot_project_copies (bot_id text not null references bots(id) on delete cascade, project_id text not null, principal_id text not null, path text not null, device text not null, inode text not null, primary key(bot_id, project_id))")
        .execute(&mut **tx.transaction_mut())
        .await?;
    let threads_applied: bool = sqlx::query_scalar(
        "select exists(select 1 from canonical_schema_migrations where version=15)",
    )
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    if !threads_applied {
        migrations::record_in(&mut tx, 15, "bot_threads").await?;
    }
    // A chat holds an ordered list of bots; the first leads. Installed chats keep the
    // one bot they had, in first place. Memory scope now follows the bindings.
    sqlx::query("create table if not exists chat_bots (chat_id integer not null references chats(id) on delete cascade, bot_id text not null references bots(id) on delete cascade, position integer not null, primary key(chat_id, bot_id))")
        .execute(&mut **tx.transaction_mut())
        .await?;
    sqlx::query("create index if not exists chat_bots_bot_idx on chat_bots(bot_id)")
        .execute(&mut **tx.transaction_mut())
        .await?;
    // Bots that still owe a reply to a message that mentioned several of them. Each row
    // waits for the run named in `after_run_id` to finish, then becomes the next turn.
    sqlx::query("create table if not exists chat_bot_turns (id integer primary key autoincrement, chat_id integer not null references chats(id) on delete cascade, bot_id text not null references bots(id) on delete cascade, after_run_id text not null)")
        .execute(&mut **tx.transaction_mut())
        .await?;
    sqlx::query(
        "create index if not exists chat_bot_turns_chat_idx on chat_bot_turns(chat_id, id)",
    )
    .execute(&mut **tx.transaction_mut())
    .await?;
    let has_chat_bot = has_column(&mut tx, "chats", "bot_id").await?;
    if has_chat_bot {
        sqlx::query("insert or ignore into chat_bots(chat_id,bot_id,position) select id,bot_id,0 from chats where bot_id is not null and exists(select 1 from bots where bots.id=chats.bot_id)")
            .execute(&mut **tx.transaction_mut())
            .await?;
        for drop in [
            "drop trigger if exists memory_original_chat_update",
            "drop trigger if exists memory_original_bot_update",
            "drop trigger if exists memory_original_bot_delete",
        ] {
            sqlx::query(drop)
                .execute(&mut **tx.transaction_mut())
                .await?;
        }
        if has_table(&mut tx, "memory_original_scope_epochs").await? {
            super::memory::create_chat_bot_scope_triggers(&mut tx).await?;
        }
        drop_column(
            &mut tx,
            "chats",
            "bot_id",
            "alter table chats drop column bot_id",
        )
        .await?;
    }
    if !applied_in(&mut tx, VERSION, NAME).await? {
        migrations::bookkeeping::add_column(
            &mut tx,
            "bots",
            "revision",
            "alter table bots add column revision integer not null default 1 check(revision>0)",
        )
        .await?;
        migrations::record_in(&mut tx, VERSION, NAME).await?;
    }
    super::bookkeeping::add_column(
        &mut tx,
        "bots",
        "secrets",
        "alter table bots add column secrets text not null default '[]'",
    )
    .await?;
    // Bots saved before generated faces have no seed; they draw from their id until edited.
    super::bookkeeping::add_column(
        &mut tx,
        "bots",
        "avatar_seed",
        "alter table bots add column avatar_seed text not null default ''",
    )
    .await?;
    // Old bots keep their provider/model pins; a missing exact selection stays null.
    migrations::bookkeeping::add_column(
        &mut tx,
        "bots",
        "model_selection",
        "alter table bots add column model_selection text",
    )
    .await?;
    add_column(
        &mut tx,
        "bots",
        "memory",
        r#"alter table bots add column memory text not null default '{"file":true,"agent":true}'"#,
    )
    .await?;
    upgrade_legacy_settings(&mut tx).await?;
    upgrade_engines(&mut tx).await?;
    let selection_migration: Option<String> =
        sqlx::query_scalar("select name from canonical_schema_migrations where version=71015102")
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    if let Some(name) = selection_migration {
        anyhow::ensure!(
            name == "bot_model_selection",
            "Bot model migration identity conflict."
        );
    } else {
        migrations::record_in(&mut tx, 71015102, "bot_model_selection").await?;
    }
    tx.commit().await
}

async fn upgrade_engines(tx: &mut crate::storage::db::Transaction<'_>) -> anyhow::Result<()> {
    const ID: i64 = 71148102;
    const NAME: &str = "simplify_bot_engines";
    if applied_in(tx, ID, NAME).await? {
        return Ok(());
    }
    // Preserve network and desktop, including the old defaults (on/headless).
    // Don't manufacture any authority for malformed or unknown engine JSON.
    sqlx::query(
        "update bots set engine=case json_extract(engine,'$.kind')
            when 'remote' then json_object('kind','sandbox','network',json('false'))
            when 'virtual_machine' then json_object('kind','virtual_machine')
            when 'container' then json_object('kind','container',
                'network',json(case json_type(engine,'$.network') when 'false' then 'false' else 'true' end),
                'desktop',json(case json_type(engine,'$.desktop') when 'true' then 'true' else 'false' end))
            end
         where case when json_valid(engine) then json_extract(engine,'$.kind') in ('remote','virtual_machine','container') else false end",
    )
    .execute(&mut **tx.transaction_mut())
    .await?;
    if has_column(tx, "agent_runs", "request_json").await? {
        sqlx::query(
            "update agent_runs set request_json=json_set(request_json,'$.engine',case json_extract(request_json,'$.engine.kind')
                 when 'remote' then json_object('kind','sandbox','network',json('false'))
                 when 'virtual_machine' then json_object('kind','virtual_machine')
                 when 'container' then json_object('kind','container',
                     'network',json(case json_type(request_json,'$.engine.network') when 'false' then 'false' else 'true' end),
                     'desktop',json(case json_type(request_json,'$.engine.desktop') when 'true' then 'true' else 'false' end))
                 end)
             where case when json_valid(request_json) then json_extract(request_json,'$.engine.kind') in ('remote','virtual_machine','container') else false end",
        )
        .execute(&mut **tx.transaction_mut())
        .await?;
    }
    migrations::record_in(tx, ID, NAME).await
}

async fn upgrade_legacy_settings(
    tx: &mut crate::storage::db::Transaction<'_>,
) -> anyhow::Result<()> {
    use kanto_contracts::bots::{BotProjects, ProjectGrant};

    for (column, statement) in [
        ("project_grants", "alter table bots add column project_grants text not null default '{}'"),
        ("tag", "alter table bots add column tag text"),
        ("browser", "alter table bots add column browser integer not null default 0 check(browser in (0,1))"),
    ] {
        add_column(tx, "bots", column, statement).await?;
    }
    let has_old_policy = has_column(tx, "bots", "approval_policy").await?;
    let has_legacy_grants = has_column(tx, "bots", "projects_json").await?;
    if has_old_policy
        || has_legacy_grants
        || has_column(tx, "bots", "machine").await?
        || has_column(tx, "bots", "notification_mode").await?
    {
        // All current authority columns exist now. Use them before dropping
        // the old settings so the trigger is never missing on a committed upgrade.
        super::connectors::replace_bot_update_trigger(tx).await?;
    }
    if has_old_policy {
        // Project use is copy-only and no longer has an ask scope.
        sqlx::query(
            r#"update bots set ask_first='["commands"]' where approval_policy is not 'auto'"#,
        )
        .execute(&mut **tx.transaction_mut())
        .await?;
    }
    if has_legacy_grants {
        #[derive(serde::Deserialize)]
        struct InstalledRow {
            project_id: String,
        }
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum InstalledGrants {
            Some(Vec<InstalledRow>),
            All {},
        }
        let rows: Vec<(String, String)> = sqlx::query_as("select id,projects_json from bots")
            .fetch_all(&mut **tx.transaction_mut())
            .await?;
        for (id, raw) in rows {
            let projects = match serde_json::from_str(&raw) {
                Ok(InstalledGrants::Some(rows)) => BotProjects::chosen(
                    rows.into_iter()
                        .map(|row| ProjectGrant::new(row.project_id))
                        .collect(),
                ),
                Ok(InstalledGrants::All {}) => BotProjects {
                    any_project: true,
                    ..Default::default()
                },
                Err(_) => BotProjects::default(),
            };
            sqlx::query("update bots set project_grants=$2 where id=$1")
                .bind(id)
                .bind(serde_json::to_string(&projects)?)
                .execute(&mut **tx.transaction_mut())
                .await?;
        }
    }
    for (column, statement) in [
        ("machine", "alter table bots drop column machine"),
        (
            "approval_policy",
            "alter table bots drop column approval_policy",
        ),
        (
            "projects_json",
            "alter table bots drop column projects_json",
        ),
        (
            "notification_mode",
            "alter table bots drop column notification_mode",
        ),
    ] {
        drop_column(tx, "bots", column, statement).await?;
    }
    Ok(())
}

/// Drop retired settings and translate installed grants after the secret-owner upgrade.
pub(super) async fn upgrade_copy_only_and_secret_ids(database: &Database) -> anyhow::Result<()> {
    const ID: i64 = 71148103;
    const NAME: &str = "copy_only_bot_grants_and_secret_ids";
    let mut tx = database.write_transaction().await?;
    if applied_in(&mut tx, ID, NAME).await? {
        return tx.commit().await;
    }
    super::connectors::replace_bot_update_trigger(&mut tx).await?;
    sqlx::query(
        "update bots set project_grants=json_object(
             'projects', json(coalesce((
                 select json_group_array(json_object('projectId',id)) from (
                   select distinct json_extract(value,'$.project_id') as id
                   from json_each(case when json_valid(bots.project_grants) then bots.project_grants end,'$.rows')
                   where case when type='object' then json_type(value,'$.project_id')='text' else false end
                     and json_extract(case when type='object' then value end,'$.mode') in ('live','copy')
                 )
             ),'[]')),
             'anyProject', json(case json_extract(project_grants,'$.others.level')
                                when 'live' then 'true' when 'copy' then 'true' else 'false' end)
         )
         where json_valid(project_grants) and json_type(project_grants,'$.projects') is null",
    ).execute(&mut **tx.transaction_mut()).await?;
    sqlx::query(
        "update bots set secrets=coalesce((
            select json_group_array(json_object('id',id)) from (
              select min(n.id) as id from named_secrets n
              where n.principal_id=bots.principal_id and not n.deleted
                and case when json_valid(n.definition) then json_extract(n.definition,'$.owner.kind')='you' else false end
                and n.project_id is null and exists(
                  select 1 from json_each(case when json_valid(bots.secrets) then bots.secrets end) g
                  where g.type='text' and g.value=json_extract(n.definition,'$.name')
                )
              group by json_extract(n.definition,'$.name') having count(*)=1
            )
         ),'[]'),
         ask_first=case when json_valid(ask_first) then (
             select json_group_array(value) from (
                 select distinct value from json_each(bots.ask_first)
                 where type='text' and value in ('commands','messages')
             )
         ) else ask_first end",
    ).execute(&mut **tx.transaction_mut()).await?;
    drop_column(
        &mut tx,
        "bots",
        "spaces",
        "alter table bots drop column spaces",
    )
    .await?;
    drop_column(
        &mut tx,
        "workspaces",
        "bot_copy_method",
        "alter table workspaces drop column bot_copy_method",
    )
    .await?;
    sqlx::query(
        "update machine_configuration set payload=json_remove(payload,'$.preferences.bots')
         where json_valid(payload) and json_type(payload,'$.preferences.bots') is not null",
    )
    .execute(&mut **tx.transaction_mut())
    .await?;
    migrations::record_in(&mut tx, ID, NAME).await?;
    tx.commit().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::db::queries::bots;
    use kanto_contracts::bots::EngineConfig;

    #[tokio::test]
    async fn installed_bot_engines_and_run_snapshots_drop_removed_settings() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        sqlx::raw_sql(
            "create table canonical_schema_migrations(version integer primary key,name text not null,applied_at integer not null);
             create table chats(id integer primary key);
             create table agent_runs(id text primary key, request_json text not null);",
        ).execute(database.pool()).await.unwrap();
        migrate(&database).await.unwrap();
        sqlx::query("delete from canonical_schema_migrations where name='simplify_bot_engines'")
            .execute(database.pool())
            .await
            .unwrap();
        for (id, old, new) in [
            (
                "remote",
                serde_json::json!({"kind":"remote","host":"lab","user":"owner","port":22,"key_secret":"key"}),
                EngineConfig::Sandbox { network: false },
            ),
            (
                "vm",
                serde_json::json!({"kind":"virtual_machine","image":"arch","cpus":7,"memory_mb":12000}),
                EngineConfig::VirtualMachine {},
            ),
            (
                "container",
                serde_json::json!({"kind":"container","image":"old","network":false,"desktop":true}),
                EngineConfig::Container {
                    network: false,
                    desktop: true,
                },
            ),
            (
                "headless",
                serde_json::json!({"kind":"container","image":"old"}),
                EngineConfig::Container {
                    network: true,
                    desktop: false,
                },
            ),
        ] {
            sqlx::query("insert into bots(id,principal_id,name,icon,agent_id,created_at,engine) values($1,'owner',$1,'','agent',1,$2)")
                .bind(id).bind(old.to_string()).execute(database.pool()).await.unwrap();
            sqlx::query("insert into agent_runs(id,request_json) values($1,$2)")
                .bind(id)
                .bind(serde_json::json!({"engine":old,"prompt":"keep this"}).to_string())
                .execute(database.pool())
                .await
                .unwrap();
            // The migration is once per installation, not once per bot.
            let _ = new;
        }
        migrate(&database).await.unwrap();
        migrate(&database).await.unwrap();
        for (id, expected) in [
            ("remote", EngineConfig::Sandbox { network: false }),
            ("vm", EngineConfig::VirtualMachine {}),
            (
                "container",
                EngineConfig::Container {
                    network: false,
                    desktop: true,
                },
            ),
            (
                "headless",
                EngineConfig::Container {
                    network: true,
                    desktop: false,
                },
            ),
        ] {
            let bot = bots::by_id(&database, "owner", id).await.unwrap().unwrap();
            assert_eq!(bot.engine, expected);
            let request: String =
                sqlx::query_scalar("select request_json from agent_runs where id=$1")
                    .bind(id)
                    .fetch_one(database.pool())
                    .await
                    .unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&request).unwrap(),
                serde_json::json!({"engine":expected,"prompt":"keep this"})
            );
        }
    }

    #[tokio::test]
    async fn revision_migration_preserves_installed_bots_and_threads() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        for sql in [
            "create table canonical_schema_migrations(version integer primary key,name text not null,applied_at integer not null)",
            "insert into canonical_schema_migrations values(15,'bot_threads',1)",
            "create table bots(id text primary key,principal_id text not null,name text not null,icon text not null,instructions text not null,agent_id text not null,provider text not null,model text not null,thinking_variant text not null,machine text not null,approval_policy text not null,created_at integer not null)",
            "create table chats(id integer primary key,bot_id text references bots(id) on delete set null)",
            "insert into bots values('retained','owner','Retained bot','agent','Keep these instructions','saved-agent','p','m','High','paired','auto',123)",
            "insert into chats values(7,'retained')",
        ] {
            sqlx::query(sql).execute(database.pool()).await.unwrap();
        }
        migrate(&database).await.unwrap();
        let retained = bots::by_id(&database, "owner", "retained")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(retained.name, "Retained bot");
        assert_eq!(retained.instructions, "Keep these instructions");
        assert_eq!(retained.agent_id, "saved-agent");
        assert_eq!(retained.provider, "p");
        assert_eq!(retained.model, "m");
        assert_eq!(retained.thinking_variant, "High");
        assert_eq!(retained.engine, EngineConfig::Host);
        assert!(retained.ask_first.is_empty());
        let machine_left: bool = sqlx::query_scalar(
            "select exists(select 1 from pragma_table_info('bots') where name='machine')",
        )
        .fetch_one(database.pool())
        .await
        .unwrap();
        assert!(!machine_left, "the old machine column is dropped");
        assert_eq!(retained.created_at, 123);
        assert_eq!(retained.revision, 1);
        assert_eq!(
            bots::for_chat(&database, 7).await.unwrap(),
            Some(retained.clone())
        );
        migrate(&database).await.unwrap();
        assert_eq!(
            bots::list(&database, "owner").await.unwrap(),
            vec![retained]
        );
    }

    #[tokio::test]
    async fn a_table_with_grants_but_no_engine_or_secrets_keeps_its_grants() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        for sql in [
            "create table canonical_schema_migrations(version integer primary key,name text not null,applied_at integer not null)",
            "insert into canonical_schema_migrations values(15,'bot_threads',1)",
            "create table bots(id text primary key,principal_id text not null,name text not null,icon text not null,instructions text not null,agent_id text not null,provider text not null,model text not null,thinking_variant text not null,machine text not null,approval_policy text not null,projects_json text not null default '{\"some\":[]}',created_at integer not null,revision integer not null default 1)",
            "create table chats(id integer primary key,bot_id text references bots(id) on delete set null)",
            "insert into bots values('granted','owner','Granted','agent','','saved-agent','p','m','','','ask','{\"all\":{\"copy\":true}}',5,3)",
        ] {
            sqlx::query(sql).execute(database.pool()).await.unwrap();
        }
        migrate(&database).await.unwrap();
        let granted = bots::by_id(&database, "owner", "granted")
            .await
            .unwrap()
            .unwrap();
        assert!(granted.projects.any_project);
        assert!(granted.projects.rows.is_empty());
        assert_eq!(granted.engine, EngineConfig::Host);
        assert!(granted.secrets.is_empty());
        assert_eq!(granted.revision, 3);
    }
}
