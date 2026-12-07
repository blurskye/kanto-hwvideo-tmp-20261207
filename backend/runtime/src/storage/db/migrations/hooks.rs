//! Additive hook schema. Semantic migration identity avoids sibling version collisions.
use crate::storage::db::{Database, Transaction};
use kanto_contracts::hooks::{HookDefinition, HookEventKind, HookScope};

const COMMAND_FOLDER: &str = "hook_command_folder_from_scope";

pub async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.transaction().await?;
    for statement in [
        "create table if not exists hook_schema_migrations(name text primary key,applied_at integer not null)",
        "create table if not exists hook_definitions(id text primary key,principal_id text not null,revision integer not null check(revision>0),activation integer not null check(activation>0),enabled integer not null check(enabled in (0,1)),retired integer not null default 0 check(retired in (0,1)),scope_kind text not null,scope_id text,event_kind text not null,sort_order integer not null,payload text not null)",
        "create index if not exists hook_definitions_scope on hook_definitions(principal_id,retired,enabled,scope_kind,scope_id,sort_order,id)",
        "create table if not exists hook_mutations(principal_id text not null,id text not null,request_hash text not null,result text not null,primary key(principal_id,id))",
        "create table if not exists hook_captures(id text primary key,principal_id text not null,run_id text,is_test integer not null check(is_test in (0,1)),payload text not null)",
        "create table if not exists hook_invocations(sequence integer primary key autoincrement,id text not null unique,principal_id text not null,capture_id text not null references hook_captures(id),event_id text not null,hook_id text not null references hook_definitions(id),definition_revision integer not null,event_fingerprint text not null,state text not null check(state in ('pending','running','passed','warned','blocked','failed','cancelled','unknown')),payload text not null,unique(capture_id,event_id,hook_id))",
        "create index if not exists hook_invocations_activity on hook_invocations(principal_id,hook_id,sequence desc)",
    ] { sqlx::query(statement).execute(&mut **tx.transaction_mut()).await?; }
    sqlx::query("insert into hook_schema_migrations(name,applied_at) values('hook_definitions_invocations_v1',$1) on conflict(name) do nothing")
        .bind(crate::storage::unix_timestamp()? as i64).execute(&mut **tx.transaction_mut()).await?;
    drop_command_folders(&mut tx).await?;
    tx.commit().await?;
    Ok(())
}

/// A hook command no longer names its folder: a hook for one project runs in that
/// project, any other in the project of the run that set it off. Drops the old field from
/// saved hooks, frozen captures and replayed save results, and turns off the saved hooks
/// that now must be for one project (a Needs you command, or a command with secrets).
async fn drop_command_folders(tx: &mut Transaction<'_>) -> anyhow::Result<()> {
    let done: bool =
        sqlx::query_scalar("select exists(select 1 from hook_schema_migrations where name=$1)")
            .bind(COMMAND_FOLDER)
            .fetch_one(&mut **tx.transaction_mut())
            .await?;
    if done {
        return Ok(());
    }
    let hooks: Vec<(String, String)> = sqlx::query_as("select id,payload from hook_definitions")
        .fetch_all(&mut **tx.transaction_mut())
        .await?;
    for (id, payload) in hooks {
        let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&payload) else {
            continue;
        };
        if !strip_command_folders(&mut value) {
            continue;
        }
        let needs_project =
            serde_json::from_value::<HookDefinition>(value.clone()).is_ok_and(|hook| {
                let draft = &hook.draft;
                !matches!(draft.scope, HookScope::Project { .. })
                    && draft.action.command().is_some_and(|command| {
                        draft.event == HookEventKind::NeedsYou || !command.secrets.is_empty()
                    })
            });
        let update = if needs_project {
            "update hook_definitions set payload=$2,revision=revision+1,activation=activation+1,enabled=0 where id=$1"
        } else {
            "update hook_definitions set payload=$2 where id=$1"
        };
        sqlx::query(update)
            .bind(id)
            .bind(serde_json::to_string(&value)?)
            .execute(&mut **tx.transaction_mut())
            .await?;
    }
    // Fixed table and column pairs, so each statement is a static string.
    for (select, update) in [
        (
            "select rowid,payload from hook_captures",
            "update hook_captures set payload=$2 where rowid=$1",
        ),
        (
            "select rowid,result from hook_mutations",
            "update hook_mutations set result=$2 where rowid=$1",
        ),
    ] {
        let rows: Vec<(i64, String)> = sqlx::query_as(select)
            .fetch_all(&mut **tx.transaction_mut())
            .await?;
        for (row, text) in rows {
            let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&text) else {
                continue;
            };
            if strip_command_folders(&mut value) {
                sqlx::query(update)
                    .bind(row)
                    .bind(serde_json::to_string(&value)?)
                    .execute(&mut **tx.transaction_mut())
                    .await?;
            }
        }
    }
    sqlx::query("insert into hook_schema_migrations(name,applied_at) values($1,$2) on conflict(name) do nothing")
        .bind(COMMAND_FOLDER)
        .bind(crate::storage::unix_timestamp()? as i64)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

/// Removes the folder from every command object (it has an executable and a cwd); a
/// scope's or file check's project stays.
fn strip_command_folders(value: &mut serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(map) => {
            let mut changed = map.contains_key("executable")
                && map.contains_key("cwd")
                && map.remove("directory_id").is_some();
            for child in map.values_mut() {
                changed |= strip_command_folders(child);
            }
            changed
        }
        serde_json::Value::Array(items) => {
            let mut changed = false;
            for item in items {
                changed |= strip_command_folders(item);
            }
            changed
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::hooks::*;

    /// A command hook as it was saved while commands named their own folder.
    fn saved(id: &str, scope: HookScope, event: HookEventKind, secrets: bool) -> serde_json::Value {
        let draft = HookDraft {
            schema_version: HOOK_SCHEMA_VERSION,
            name: id.into(),
            event,
            scope,
            filter: HookFilter::default(),
            action: HookAction::Command {
                command: HookCommand {
                    executable: "/bin/true".into(),
                    arguments: vec![],
                    cwd: ".".into(),
                    secrets: if secrets {
                        vec![HookSecretBinding {
                            secret_id: "token".into(),
                            expected_revision: 1,
                            environment_name: "TOKEN".into(),
                        }]
                    } else {
                        vec![]
                    },
                },
            },
            timeout_seconds: 30,
            failure_policy: HookFailurePolicy::Warn,
            order: 0,
        };
        let mut value = serde_json::to_value(HookDefinition {
            id: id.into(),
            revision: 1,
            enabled: true,
            draft,
        })
        .unwrap();
        value["draft"]["action"]["command"]["directory_id"] = "old-folder".into();
        value
    }

    #[tokio::test]
    async fn command_folders_are_dropped_and_hooks_that_now_need_a_project_turn_off() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        migrate(&database).await.unwrap();
        sqlx::query("delete from hook_schema_migrations where name=$1")
            .bind(COMMAND_FOLDER)
            .execute(database.pool())
            .await
            .unwrap();
        let project = HookScope::Project {
            directory_id: "kanto".into(),
        };
        // (id, scope, event, secrets, still on)
        let hooks = [
            (
                "everywhere",
                HookScope::Machine,
                HookEventKind::BeforeTool,
                false,
                true,
            ),
            (
                "project-secrets",
                project.clone(),
                HookEventKind::BeforeTool,
                true,
                true,
            ),
            (
                "needs-you",
                HookScope::Machine,
                HookEventKind::NeedsYou,
                false,
                false,
            ),
            (
                "bot-secrets",
                HookScope::Bot {
                    bot_id: "bot".into(),
                },
                HookEventKind::BeforeTool,
                true,
                false,
            ),
        ];
        for (id, scope, event, secrets, _) in &hooks {
            sqlx::query("insert into hook_definitions(id,principal_id,revision,activation,enabled,retired,scope_kind,scope_id,event_kind,sort_order,payload) values($1,'owner',1,1,1,0,'machine',null,$2,0,$3)")
                .bind(*id)
                .bind(serde_json::to_string(event).unwrap())
                .bind(saved(id, scope.clone(), *event, *secrets).to_string())
                .execute(database.pool())
                .await
                .unwrap();
        }
        let capture = serde_json::json!({"hooks": [{"definition": saved("project-secrets", project, HookEventKind::BeforeTool, true)}]});
        sqlx::query("insert into hook_captures(id,principal_id,run_id,is_test,payload) values('capture','owner','run',0,$1)")
            .bind(capture.to_string())
            .execute(database.pool())
            .await
            .unwrap();
        migrate(&database).await.unwrap();
        // Running it again changes nothing.
        migrate(&database).await.unwrap();

        for (id, _, _, _, stays_on) in &hooks {
            let (payload, enabled, revision): (String, bool, i64) =
                sqlx::query_as("select payload,enabled,revision from hook_definitions where id=$1")
                    .bind(*id)
                    .fetch_one(database.pool())
                    .await
                    .unwrap();
            assert!(!payload.contains("old-folder"), "{id}");
            serde_json::from_str::<HookDefinition>(&payload)
                .unwrap_or_else(|error| panic!("{id} reads under the current contract: {error}"));
            assert_eq!(enabled, *stays_on, "{id}");
            assert_eq!(revision, if *stays_on { 1 } else { 2 }, "{id}");
        }
        let payload: String =
            sqlx::query_scalar("select payload from hook_captures where id='capture'")
                .fetch_one(database.pool())
                .await
                .unwrap();
        let capture: serde_json::Value = serde_json::from_str(&payload).unwrap();
        let definition = &capture["hooks"][0]["definition"];
        assert!(definition["draft"]["action"]["command"]
            .get("directory_id")
            .is_none());
        // The scope's own project is not a command folder; it stays.
        assert_eq!(definition["draft"]["scope"]["directory_id"], "kanto");
        serde_json::from_value::<HookDefinition>(definition.clone()).unwrap();
    }
}
