//! Append-only installed tool custody. No defaults, grants or seeded records
//! are rewritten; a foreign canonical version owner refuses before schema work.
use crate::storage::db::Database;
const VERSION: i64 = 710045;
const NAME: &str = "installed_wasm_instructions_mcp_and_tool_policy";

pub async fn migrate(db: &Database) -> anyhow::Result<()> {
    let mut tx = db.write_transaction().await?;
    sqlx::query("create table if not exists canonical_schema_migrations(version integer primary key,name text not null,applied_at integer not null)")
        .execute(&mut **tx.transaction_mut()).await?;
    let applied: Option<String> =
        sqlx::query_scalar("select name from canonical_schema_migrations where version=$1")
            .bind(VERSION)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    if let Some(name) = applied {
        anyhow::ensure!(
            name == NAME,
            "Installed tool migration version belongs to another owner."
        );
        tx.rollback().await?;
        return Ok(());
    }
    for sql in [
        "create table if not exists installed_extension_settings(id text primary key, principal_id text not null references users(id), revision integer not null check(revision>0), bundle blob not null, digest text not null, enabled boolean not null default false, granted_tools text not null default '[]', instructions_granted boolean not null default false, deleted boolean not null default false)",
        "create table if not exists installed_extension_versions(id text not null references installed_extension_settings(id), revision integer not null, bundle blob not null, digest text not null, primary key(id,revision))",
        "create table if not exists tool_policy_settings(principal_id text primary key references users(id), revision integer not null check(revision>0), policy text not null)",
        "create table if not exists mcp_server_settings(id text primary key, principal_id text not null references users(id), revision integer not null check(revision>0), definition text not null, enabled boolean not null default false, granted_tools text not null default '[]', tools text not null default '[]', discovery text not null default '\"never\"', deleted boolean not null default false)",
        "create table if not exists mcp_discovery_intents(operation_id text primary key, server_id text not null references mcp_server_settings(id), principal_id text not null references users(id), revision integer not null, state text not null check(state in ('pending','confirmed','unknown')))",
    ] {
        sqlx::query(sql)
            .execute(&mut **tx.transaction_mut())
            .await?;
    }
    sqlx::query(
        "insert into canonical_schema_migrations(version,name,applied_at) values($1,$2,$3)",
    )
    .bind(VERSION)
    .bind(NAME)
    .bind(i64::try_from(crate::storage::unix_timestamp()?)?)
    .execute(&mut **tx.transaction_mut())
    .await?;
    tx.commit().await
}

pub(super) async fn upgrade_policy_internet(database: &Database) -> anyhow::Result<()> {
    const VERSION: i64 = 71107204;
    const NAME: &str = "tool_policy_internet";
    if super::applied(database, VERSION).await? {
        return Ok(());
    }
    let mut tx = database.write_transaction().await?;
    // The old decoder enabled Internet only when the field was absent.
    sqlx::query(
        "update tool_policy_settings set policy=json_insert(policy,'$.internet',json('true'))
         where case when json_valid(policy) then json_type(policy)='object'
             and json_type(policy,'$.internet') is null end",
    )
    .execute(&mut **tx.transaction_mut())
    .await?;
    super::record_in(&mut tx, VERSION, NAME).await?;
    tx.commit().await
}

pub(super) async fn upgrade_rule_choices(database: &Database) -> anyhow::Result<()> {
    const VERSION: i64 = 71107202;
    const NAME: &str = "tool_rule_choices";
    if super::applied(database, VERSION).await? {
        return Ok(());
    }
    let mut tx = database.write_transaction().await?;
    let rows: Vec<(String, String)> =
        sqlx::query_as("select principal_id,policy from tool_policy_settings")
            .fetch_all(&mut **tx.transaction_mut())
            .await?;
    for (principal, json) in rows {
        let Ok(mut value) = serde_json::from_str(&json) else {
            continue;
        };
        if upgrade_rules(&mut value) {
            sqlx::query("update tool_policy_settings set policy=$1 where principal_id=$2")
                .bind(serde_json::to_string(&value)?)
                .bind(principal)
                .execute(&mut **tx.transaction_mut())
                .await?;
        }
    }
    super::record_in(&mut tx, VERSION, NAME).await?;
    tx.commit().await
}

/// Only persisted rules may use the old field. Unknown or mixed rules
/// are left for the strict contract parser to reject.
fn upgrade_rules(policy: &mut serde_json::Value) -> bool {
    let Some(rules) = policy
        .get_mut("rules")
        .and_then(|rules| rules.as_array_mut())
    else {
        return false;
    };
    let mut changed = false;
    for fields in rules.iter_mut().filter_map(|rule| rule.as_object_mut()) {
        if fields.contains_key("rule") {
            continue;
        }
        let choice = match fields.get("approval").and_then(|value| value.as_str()) {
            Some("inherit") => "allow",
            Some("deny" | "always_ask") => "block",
            _ => continue,
        };
        fields.remove("approval");
        fields.insert("rule".into(), choice.into());
        changed = true;
    }
    changed
}

/// Preserve uniquely matched rules and block shared matches for owner review.
pub(super) async fn upgrade_extension_tool_keys(database: &Database) -> anyhow::Result<()> {
    use kanto_contracts::extension_settings::tool_key;
    use std::collections::{BTreeMap, BTreeSet};

    #[derive(serde::Serialize, serde::Deserialize)]
    struct LegacyPolicy {
        rules: Vec<LegacyRule>,
        #[serde(flatten)]
        other: serde_json::Map<String, serde_json::Value>,
    }
    #[derive(serde::Serialize, serde::Deserialize)]
    struct LegacyRule {
        tool: String,
        #[serde(flatten)]
        fields: serde_json::Map<String, serde_json::Value>,
    }

    const VERSION: i64 = 71107205;
    const NAME: &str = "extension_tool_keys";
    if super::applied(database, VERSION).await? {
        return Ok(());
    }
    let mut tx = database.write_transaction().await?;
    let rows: Vec<(String, String)> =
        sqlx::query_as("select principal_id,policy from tool_policy_settings")
            .fetch_all(&mut **tx.transaction_mut())
            .await?;
    for (principal, json) in rows {
        let Ok(mut policy) = serde_json::from_str::<LegacyPolicy>(&json) else {
            continue;
        };
        let legacy = |key: &str| {
            key.starts_with("extension:") && !key.contains('~') && key.matches(':').count() > 2
        };
        if !policy.rules.iter().any(|rule| legacy(&rule.tool)) {
            continue;
        }
        let pairs: Vec<(String, String)> = sqlx::query_as(
            "select distinct e.id,json_extract(tool.value,'$.id') \
             from installed_extension_settings e join installed_extension_versions v on v.id=e.id, \
             json_each(cast(v.bundle as text),'$.manifest.contributes.tools') tool \
             where e.principal_id=$1 and json_type(tool.value,'$.id')='text' \
             and 'extension:' || e.id || ':' || json_extract(tool.value,'$.id') \
                 in (select json_extract(value,'$.tool') from json_each($2,'$.rules'))",
        )
        .bind(&principal)
        .bind(&json)
        .fetch_all(&mut **tx.transaction_mut())
        .await?;
        let mut keys: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (extension, tool) in pairs {
            keys.entry(format!("extension:{extension}:{tool}"))
                .or_default()
                .push(tool_key(&extension, &tool));
        }
        let mut existing: BTreeSet<_> = policy.rules.iter().map(|rule| rule.tool.clone()).collect();
        let mut changed = false;
        let mut blocks = Vec::new();
        policy.rules.retain_mut(|rule| {
            let Some(candidates) = keys.get(&rule.tool).filter(|_| legacy(&rule.tool)) else {
                return true;
            };
            if let [key] = candidates.as_slice() {
                if existing.insert(key.clone()) {
                    rule.tool.clone_from(key);
                    changed = true;
                }
                return true;
            }
            // An absent rule would leave a separately granted tool unrestricted.
            // Preserve any explicit canonical rule, but never copy a shared grant.
            for key in candidates {
                if existing.insert(key.clone()) {
                    blocks.push(LegacyRule {
                        tool: key.clone(),
                        fields: [
                            ("enabled".into(), true.into()),
                            ("granted".into(), false.into()),
                            ("rule".into(), "block".into()),
                        ]
                        .into_iter()
                        .collect(),
                    });
                }
            }
            changed = true;
            false
        });
        policy.rules.extend(blocks);
        if changed {
            sqlx::query("update tool_policy_settings set policy=$1 where principal_id=$2")
                .bind(serde_json::to_string(&policy)?)
                .bind(principal)
                .execute(&mut **tx.transaction_mut())
                .await?;
        }
    }
    super::record_in(&mut tx, VERSION, NAME).await?;
    tx.commit().await
}

/// Convert persisted policies and installed grants before dropping the old columns.
pub(super) async fn upgrade_tool_approvals(database: &Database) -> anyhow::Result<()> {
    use kanto_contracts::{
        extension_settings::tool_key,
        tools::policy::{ToolApproval, ToolPolicy, ToolRule},
    };
    use std::collections::{BTreeMap, BTreeSet};

    const VERSION: i64 = 71107206;
    if super::applied(database, VERSION).await? {
        return Ok(());
    }
    let mut tx = database.write_transaction().await?;
    let policies: Vec<(String, i64, String)> =
        sqlx::query_as("select principal_id,revision,policy from tool_policy_settings")
            .fetch_all(&mut **tx.transaction_mut())
            .await?;
    let mut policies: BTreeMap<_, _> = policies
        .into_iter()
        .map(|(principal, revision, json)| (principal, (revision, json)))
        .collect();
    let mut tools = BTreeMap::<String, BTreeMap<String, bool>>::new();
    let mcp: Vec<(String, String, String, bool)> = sqlx::query_as(
        "select s.principal_id,s.id,json_extract(t.value,'$.name'),
                exists(select 1 from json_each(s.granted_tools) g where g.value=json_extract(t.value,'$.name'))
         from mcp_server_settings s, json_each(s.tools) t
         where not s.deleted"
    ).fetch_all(&mut **tx.transaction_mut()).await?;
    for (principal, id, tool, granted) in mcp {
        tools
            .entry(principal)
            .or_default()
            .insert(format!("mcp:{id}:{tool}"), granted);
    }
    let extensions: Vec<(String, String, String, bool)> = sqlx::query_as(
        "select s.principal_id,s.id,json_extract(t.value,'$.id'),
                exists(select 1 from json_each(s.granted_tools) g where g.value=json_extract(t.value,'$.id'))
         from installed_extension_settings s, json_each(cast(s.bundle as text),'$.manifest.contributes.tools') t
         where not s.deleted"
    ).fetch_all(&mut **tx.transaction_mut()).await?;
    for (principal, id, tool, granted) in extensions {
        tools
            .entry(principal)
            .or_default()
            .insert(tool_key(&id, &tool), granted);
    }
    for principal in tools.keys() {
        policies
            .entry(principal.clone())
            .or_insert_with(|| (0, r#"{"rules":[],"internet":true}"#.into()));
    }
    for (principal, (revision, json)) in policies {
        let mut policy: serde_json::Value = serde_json::from_str(&json)?;
        let rules = policy["rules"]
            .as_array_mut()
            .ok_or_else(|| anyhow::anyhow!("Stored tool rules are not a list."))?;
        let known = tools.remove(&principal).unwrap_or_default();
        let mut seen = BTreeSet::new();
        rules.retain(|rule| {
            let Some(key) = rule["tool"].as_str() else {
                return true;
            };
            ToolApproval::for_tool(key).is_on() || known.contains_key(key)
        });
        for value in rules.iter_mut() {
            let rule = value
                .as_object_mut()
                .ok_or_else(|| anyhow::anyhow!("Invalid stored tool rule."))?;
            let key = rule
                .get("tool")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("Missing stored tool key."))?
                .to_owned();
            seen.insert(key.clone());
            let Some(old_choice) = rule.remove("rule") else {
                continue;
            };
            let enabled = rule
                .remove("enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let granted = rule
                .remove("granted")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            // Old Allow followed access rules; it never bypassed review.
            let approval = match old_choice.as_str() {
                Some("allow") if enabled && granted && known.get(&key) != Some(&false) => {
                    ToolApproval::Default
                }
                Some("allow" | "block") => ToolApproval::Off,
                _ => anyhow::bail!("Invalid stored tool approval."),
            };
            rule.insert("approval".into(), serde_json::to_value(approval)?);
        }
        for (key, granted) in known {
            if granted && !seen.contains(&key) {
                let mut rule = ToolRule::unrestricted(key);
                rule.set_on(true);
                rules.push(serde_json::to_value(rule)?);
            }
        }
        let policy: ToolPolicy = serde_json::from_value(policy)?;
        let payload = serde_json::to_string(&policy)?;
        if (revision == 0 && policy == ToolPolicy::default()) || payload == json {
            continue;
        }
        let next = revision
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("Tool policy revision exhausted."))?;
        sqlx::query("insert into tool_policy_settings(principal_id,revision,policy) values($1,$2,$3)
                     on conflict(principal_id) do update set revision=excluded.revision,policy=excluded.policy")
            .bind(principal).bind(next).bind(payload)
            .execute(&mut **tx.transaction_mut()).await?;
    }
    for (table, statement) in [
        (
            "mcp_server_settings",
            "alter table mcp_server_settings drop column granted_tools",
        ),
        (
            "installed_extension_settings",
            "alter table installed_extension_settings drop column granted_tools",
        ),
    ] {
        super::bookkeeping::drop_column(&mut tx, table, "granted_tools", statement).await?;
    }
    super::record_in(&mut tx, VERSION, "three_way_tool_approvals").await?;
    tx.commit().await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn repeat_migration_preserves_disabled_users_and_unrelated_exact_bytes() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::queries::identity::migrate(&db)
            .await
            .unwrap();
        sqlx::query("insert into users values('disabled','disabled','admin',false,1,1)")
            .execute(db.pool())
            .await
            .unwrap();
        sqlx::query("create table preserved(bytes blob)")
            .execute(db.pool())
            .await
            .unwrap();
        let bytes = "👩‍💻\r\n留める\0\n".as_bytes();
        sqlx::query("insert into preserved values($1)")
            .bind(bytes)
            .execute(db.pool())
            .await
            .unwrap();
        migrate(&db).await.unwrap();
        migrate(&db).await.unwrap();
        assert_eq!(
            sqlx::query_scalar::<_, Vec<u8>>("select bytes from preserved")
                .fetch_one(db.pool())
                .await
                .unwrap(),
            bytes
        );
        assert!(!sqlx::query_scalar::<_, bool>("select enabled from users")
            .fetch_one(db.pool())
            .await
            .unwrap());
        assert_eq!(
            sqlx::query_scalar::<_, i64>("select count(*) from tool_policy_settings")
                .fetch_one(db.pool())
                .await
                .unwrap(),
            0
        );
        assert_eq!(
            sqlx::query_scalar::<_, String>(
                "select name from canonical_schema_migrations where version=$1"
            )
            .bind(VERSION)
            .fetch_one(db.pool())
            .await
            .unwrap(),
            NAME
        );
    }
    #[tokio::test]
    async fn foreign_version_owner_refuses_without_installing_tool_tables() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        sqlx::query("create table canonical_schema_migrations(version integer primary key,name text not null,applied_at integer not null)")
            .execute(db.pool()).await.unwrap();
        sqlx::query("insert into canonical_schema_migrations values($1,'another_owner',0)")
            .bind(VERSION)
            .execute(db.pool())
            .await
            .unwrap();
        assert!(migrate(&db).await.is_err());
        assert_eq!(
            sqlx::query_scalar::<_, String>(
                "select name from canonical_schema_migrations where version=$1"
            )
            .bind(VERSION)
            .fetch_one(db.pool())
            .await
            .unwrap(),
            "another_owner"
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>(
                "select count(*) from sqlite_schema where name='installed_extension_settings'"
            )
            .fetch_one(db.pool())
            .await
            .unwrap(),
            0
        );
    }
}
