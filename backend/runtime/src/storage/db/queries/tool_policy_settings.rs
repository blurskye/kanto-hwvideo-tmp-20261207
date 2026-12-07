use crate::storage::db::Transaction;
use kanto_contracts::events::{AppEvent, ChangeDomain};
use kanto_contracts::tools::policy::*;

/// The policy was saved at a different revision.
#[derive(Debug)]
pub struct ToolPolicyRevisionConflict;

impl std::fmt::Display for ToolPolicyRevisionConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tool policy revision changed.")
    }
}

impl std::error::Error for ToolPolicyRevisionConflict {}

pub async fn load(tx: &mut Transaction<'_>, principal: &str) -> anyhow::Result<ToolPolicyView> {
    let row: Option<(i64, String)> =
        sqlx::query_as("select revision,policy from tool_policy_settings where principal_id=$1")
            .bind(principal)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    match row {
        Some((revision, json)) => Ok(ToolPolicyView {
            tools: Vec::new(),
            revision,
            policy: serde_json::from_str(&json)?,
        }),
        None => Ok(ToolPolicyView {
            tools: Vec::new(),
            revision: 0,
            policy: ToolPolicy::default(),
        }),
    }
}
pub async fn save(
    tx: &mut Transaction<'_>,
    principal: &str,
    request: &SaveToolPolicy,
) -> anyhow::Result<ToolPolicyView> {
    let current = load(tx, principal).await?;
    anyhow::ensure!(
        current.revision == request.expected_revision,
        ToolPolicyRevisionConflict
    );
    let revision = request
        .expected_revision
        .checked_add(1)
        .ok_or_else(|| anyhow::anyhow!("Tool policy revision exhausted."))?;
    sqlx::query("insert into tool_policy_settings(principal_id,revision,policy) values($1,$2,$3) on conflict(principal_id) do update set revision=excluded.revision,policy=excluded.policy where tool_policy_settings.revision=$4")
        .bind(principal).bind(revision).bind(serde_json::to_string(&request.policy)?).bind(request.expected_revision)
        .execute(&mut **tx.transaction_mut()).await?;
    tx.publish(
        principal,
        AppEvent::DataChanged {
            domain: ChangeDomain::ToolPolicy,
        },
    );
    Ok(ToolPolicyView {
        tools: Vec::new(),
        revision,
        policy: request.policy.clone(),
    })
}

pub(crate) fn active_installed(policy: &ToolPolicy) -> Vec<&str> {
    policy
        .rules
        .iter()
        .filter(|rule| {
            ToolApproval::for_tool(&rule.tool) == ToolApproval::Off && rule.approval.is_on()
        })
        .map(|rule| rule.tool.as_str())
        .collect()
}

/// Match exact current tool keys, including tools from disabled installations.
pub(crate) async fn installed_count(
    tx: &mut Transaction<'_>,
    principal: &str,
    keys: &[&str],
    only_enabled: bool,
) -> anyhow::Result<usize> {
    if keys.is_empty() {
        return Ok(0);
    }
    let count: i64 = sqlx::query_scalar(
        "select count(*) from json_each($2) g where exists (
            select 1 from mcp_server_settings s, json_each(s.tools) t
            where s.principal_id=$1 and (not $3 or s.enabled=true) and s.deleted=false
            and g.value='mcp:'||s.id||':'||json_extract(t.value,'$.name')
        ) or exists (
            select 1 from installed_extension_settings s,
                json_each(cast(s.bundle as text),'$.manifest.contributes.tools') t
            where s.principal_id=$1 and (not $3 or s.enabled=true) and s.deleted=false
            and g.value='extension:'||replace(s.id,':','~')||':'||replace(json_extract(t.value,'$.id'),':','~')
        )",
    )
    .bind(principal).bind(serde_json::to_string(keys)?).bind(only_enabled)
    .fetch_one(&mut **tx.transaction_mut()).await?;
    Ok(usize::try_from(count)?)
}

/// Remove rules for deleted tools in the same transaction as the installation change.
pub(crate) async fn prune_installed(
    tx: &mut Transaction<'_>,
    principal: &str,
    prefix: &str,
    keep: impl IntoIterator<Item = String>,
) -> anyhow::Result<()> {
    let mut view = load(tx, principal).await?;
    let keep: std::collections::BTreeSet<_> = keep.into_iter().collect();
    let before = view.policy.rules.len();
    view.policy
        .rules
        .retain(|rule| !rule.tool.starts_with(prefix) || keep.contains(&rule.tool));
    if view.policy.rules.len() != before {
        save(
            tx,
            principal,
            &SaveToolPolicy {
                expected_revision: view.revision,
                policy: view.policy,
            },
        )
        .await?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn internet_saves_under_the_policy_revision() {
        let db = crate::storage::db::Database::connect("sqlite::memory:")
            .await
            .unwrap();
        crate::storage::db::queries::identity::migrate(&db)
            .await
            .unwrap();
        crate::storage::db::migrations::installed_tool_settings::migrate(&db)
            .await
            .unwrap();
        sqlx::query("insert into users values('owner','owner','admin',true,1,1)")
            .execute(db.pool())
            .await
            .unwrap();
        sqlx::query("insert into tool_policy_settings values ('owner',7,$1)")
            .bind(r#"{"rules":[],"internet":true}"#)
            .execute(db.pool())
            .await
            .unwrap();

        let mut events = db.signals().subscribe();
        let mut tx = db.write_transaction().await.unwrap();
        let mut current = load(&mut tx, "owner").await.unwrap();
        assert!(current.policy.internet);
        current.policy.internet = false;
        let saved = save(
            &mut tx,
            "owner",
            &SaveToolPolicy {
                expected_revision: current.revision,
                policy: current.policy,
            },
        )
        .await
        .unwrap();
        assert!(events.is_empty());
        tx.commit().await.unwrap();
        let event = events.try_recv().unwrap();
        assert_eq!(event.principal, "owner");
        assert_eq!(
            event.event,
            AppEvent::DataChanged {
                domain: ChangeDomain::ToolPolicy
            }
        );
        let mut tx = db.transaction().await.unwrap();
        assert_eq!(saved.revision, 8);
        assert!(!saved.policy.internet);
        assert_eq!(load(&mut tx, "owner").await.unwrap(), saved);
    }

    #[tokio::test]
    async fn rollback_and_aba_revision_do_not_restore_old_authority() {
        let db = crate::storage::db::Database::connect("sqlite::memory:")
            .await
            .unwrap();
        crate::storage::db::queries::identity::migrate(&db)
            .await
            .unwrap();
        crate::storage::db::migrations::installed_tool_settings::migrate(&db)
            .await
            .unwrap();
        sqlx::query("insert into users values('owner','owner','admin',true,1,1)")
            .execute(db.pool())
            .await
            .unwrap();
        let mut tx = db.write_transaction().await.unwrap();
        save(
            &mut tx,
            "owner",
            &SaveToolPolicy {
                expected_revision: 0,
                policy: ToolPolicy::default(),
            },
        )
        .await
        .unwrap();
        tx.rollback().await.unwrap();
        let mut tx = db.write_transaction().await.unwrap();
        assert_eq!(load(&mut tx, "owner").await.unwrap().revision, 0);
        for revision in 0..3 {
            save(
                &mut tx,
                "owner",
                &SaveToolPolicy {
                    expected_revision: revision,
                    policy: ToolPolicy::default(),
                },
            )
            .await
            .unwrap();
        }
        let conflict = save(
            &mut tx,
            "owner",
            &SaveToolPolicy {
                expected_revision: 1,
                policy: ToolPolicy::default(),
            },
        )
        .await
        .unwrap_err();
        assert!(conflict.is::<ToolPolicyRevisionConflict>());
        tx.commit().await.unwrap();
    }
}
