use crate::storage::db::Transaction;
use futures_util::TryStreamExt;
use kanto_contracts::{mcp::McpToolSummary, mcp_settings::*, MAX_JSON_RESPONSE_BYTES};
type Row = (String, i64, String, bool, String, String);

#[derive(Debug)]
pub struct RevisionConflict;
impl std::fmt::Display for RevisionConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MCP revision changed; reload before retrying.")
    }
}
impl std::error::Error for RevisionConflict {}
fn decode(
    r: Row,
    policy: &kanto_contracts::tools::policy::ToolPolicyView,
) -> anyhow::Result<McpServerView> {
    let definition: McpDefinition = serde_json::from_str(&r.2)?;
    let tools: Vec<McpToolSummary> = serde_json::from_str(&r.4)?;
    let reference = McpRef {
        id: r.0,
        revision: r.1,
    };
    let allowed_tools = tools
        .iter()
        .filter(|tool| {
            policy
                .policy
                .approval(&reference.tool_policy_key(&tool.name))
                .is_on()
        })
        .map(|tool| tool.name.clone())
        .collect();
    Ok(McpServerView {
        reference,
        definition,
        enabled: r.3,
        policy_revision: policy.revision,
        allowed_tools,
        tools,
        discovery: serde_json::from_str(&r.5)?,
    })
}
pub async fn load(
    tx: &mut Transaction<'_>,
    p: &str,
    id: &str,
) -> anyhow::Result<Option<McpServerView>> {
    let row:Option<Row>=sqlx::query_as("select id,revision,definition,enabled,tools,discovery from mcp_server_settings where principal_id=$1 and id=$2 and deleted=false")
        .bind(p).bind(id).fetch_optional(&mut **tx.transaction_mut()).await?;
    let Some(row) = row else { return Ok(None) };
    let policy = super::tool_policy_settings::load(tx, p).await?;
    Ok(Some(decode(row, &policy)?))
}
pub(crate) async fn allowed_tools(
    tx: &mut Transaction<'_>,
    principal: &str,
    project: Option<&str>,
    host_commands: bool,
    active: &[&str],
) -> anyhow::Result<Vec<(McpRef, String, McpToolSummary)>> {
    let rows: Vec<(String, i64, String, String)> = sqlx::query_as(r#"select s.id,s.revision,json_extract(s.definition,'$.label'),t.value
        from mcp_server_settings s join json_each(s.tools) t
        where s.principal_id=$1 and s.enabled=true and s.deleted=false and s.discovery='"confirmed"'
          and (json_extract(s.definition,'$.transport.kind')='streamable_http'
               or ($2 and json_extract(s.definition,'$.transport.kind')='stdio'
                   and json_extract(s.definition,'$.transport.project_id') in ('',coalesce($3,''))))
          and exists(select 1 from json_each($4) g where g.value='mcp:'||s.id||':'||json_extract(t.value,'$.name'))
        order by s.id,t.key limit 257"#)
        .bind(principal).bind(host_commands).bind(project).bind(serde_json::to_string(active)?).fetch_all(&mut **tx.transaction_mut()).await?;
    anyhow::ensure!(
        rows.len() <= 256,
        "Installed MCP tools exceed admission bound."
    );
    rows.into_iter()
        .map(|(id, revision, label, tool)| {
            Ok((McpRef { id, revision }, label, serde_json::from_str(&tool)?))
        })
        .collect()
}

// Leave room for the response envelope, cursor and separators under the client's 4 MiB limit.
const PAGE_ITEM_BYTES: usize = 4 * 1024 * 1024 - 4096;

pub(crate) fn check_discovery_size(
    row: &McpServerView,
    tools: &[McpToolSummary],
) -> anyhow::Result<()> {
    let base = serde_json::to_vec(&row.definition)?.len();
    let tools_bytes = serde_json::to_vec(tools)?.len();
    // Reserve space for up to 256 grant names and the rest of the server view.
    let grants_bytes = 256 * (tools.iter().map(|tool| tool.name.len()).max().unwrap_or(0) + 3);
    anyhow::ensure!(
        base + tools_bytes + grants_bytes + 1024 <= PAGE_ITEM_BYTES,
        "MCP discovery metadata exceeds the settings limit."
    );
    Ok(())
}

fn page_overhead(next_after: Option<String>) -> anyhow::Result<usize> {
    Ok(serde_json::to_vec(&McpPage {
        items: Vec::new(),
        next_after,
    })?
    .len())
}

/// A new definition must fit on a page by itself, even at its largest revision.
pub(crate) fn definition_fits_page(definition: &McpDefinition) -> anyhow::Result<bool> {
    let view = McpServerView {
        reference: McpRef {
            id: definition.id.clone(),
            revision: i64::MAX,
        },
        definition: definition.clone(),
        enabled: false,
        policy_revision: i64::MAX,
        allowed_tools: Vec::new(),
        tools: Vec::new(),
        discovery: DiscoveryState::Confirmed,
    };
    let overhead = page_overhead(Some(definition.id.clone()))?.max(page_overhead(None)?);
    Ok(serde_json::to_vec(&view)?.len() + overhead <= MAX_JSON_RESPONSE_BYTES)
}

pub(crate) fn settings_view(view: McpServerView) -> anyhow::Result<McpServerView> {
    Ok(bounded_view(view, MAX_JSON_RESPONSE_BYTES)?.0)
}

/// Keep oversized rows manageable without changing the stored definition or schemas.
fn bounded_view(mut view: McpServerView, limit: usize) -> anyhow::Result<(McpServerView, usize)> {
    let mut size = serde_json::to_vec(&view)?.len();
    if size > limit {
        for tool in &mut view.tools {
            tool.input_schema = serde_json::Value::Null;
            tool.description.clear();
        }
        size = serde_json::to_vec(&view)?.len();
    }
    if size > limit {
        // Older HTTP definitions had no URL bound. An empty URL is not a valid
        // replacement; the row still shows its label, credentials and controls.
        if let McpTransport::StreamableHttp { endpoint, .. } = &mut view.definition.transport {
            endpoint.clear();
            size = serde_json::to_vec(&view)?.len();
        }
    }
    anyhow::ensure!(size <= limit, "MCP settings exceed response bounds.");
    Ok((view, size))
}

pub async fn list(tx: &mut Transaction<'_>, p: &str, after: &str) -> anyhow::Result<McpPage> {
    let policy = super::tool_policy_settings::load(tx, p).await?;
    let mut rows = sqlx::query_as::<_, Row>("select id,revision,definition,enabled,tools,discovery from mcp_server_settings where principal_id=$1 and deleted=false and id>$2 order by id limit 101")
        .bind(p)
        .bind(after)
        .fetch(&mut **tx.transaction_mut());
    let mut bytes = 0;
    let mut items = Vec::new();
    let mut next_after = None;
    let mut next = rows.try_next().await?;
    while let Some(row) = next {
        if items.len() == 100 {
            break;
        }
        next = rows.try_next().await?;
        let cursor = next.as_ref().map(|_| row.0.clone());
        let limit = MAX_JSON_RESPONSE_BYTES - page_overhead(cursor.clone())?;
        let (view, size) = bounded_view(decode(row, &policy)?, limit)?;
        let separator = if items.is_empty() { 0 } else { 1 };
        if bytes + size + separator > limit {
            break;
        }
        bytes += size + separator;
        items.push(view);
        next_after = cursor;
    }
    Ok(McpPage { items, next_after })
}
pub async fn save(
    tx: &mut Transaction<'_>,
    p: &str,
    r: &SaveMcpServer,
) -> anyhow::Result<McpServerView> {
    let current = load(tx, p, &r.definition.id).await?;
    anyhow::ensure!(
        current.as_ref().map(|v| v.reference.revision) == r.expected_revision,
        RevisionConflict
    );
    if let Some(current) = current
        .as_ref()
        .filter(|view| view.definition == r.definition)
    {
        return Ok(current.clone());
    }
    // A transport edit must reconfirm tools before effects, but a display-name edit does not.
    let discovery = match current.as_ref() {
        None => DiscoveryState::Never,
        Some(view)
            if view.discovery != DiscoveryState::Pending
                && view.definition.transport == r.definition.transport =>
        {
            view.discovery
        }
        Some(_) => DiscoveryState::Unknown,
    };
    let rev = r
        .expected_revision
        .unwrap_or(0)
        .checked_add(1)
        .ok_or_else(|| anyhow::anyhow!("MCP revision exhausted."))?;
    let changed=sqlx::query("insert into mcp_server_settings(id,principal_id,revision,definition) values($1,$2,$3,$4) on conflict(id) do update set revision=mcp_server_settings.revision+1,definition=excluded.definition,discovery=$6,deleted=false where mcp_server_settings.principal_id=$2 and ((mcp_server_settings.revision=$5 and mcp_server_settings.deleted=false) or ($5=0 and mcp_server_settings.deleted=true))")
        .bind(&r.definition.id).bind(p).bind(rev).bind(serde_json::to_string(&r.definition)?).bind(r.expected_revision.unwrap_or(0)).bind(serde_json::to_string(&discovery)?).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(changed == 1, RevisionConflict);
    invalidate_discovery(tx, p, &r.definition.id).await?;
    Ok(load(tx, p, &r.definition.id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("MCP missing."))?)
}
pub async fn configure(
    tx: &mut Transaction<'_>,
    p: &str,
    r: &ConfigureMcpServer,
) -> anyhow::Result<McpServerView> {
    let changed=sqlx::query("update mcp_server_settings set revision=revision+1,enabled=$1,discovery=case when discovery='\"pending\"' then '\"unknown\"' else discovery end where principal_id=$2 and id=$3 and revision=$4 and deleted=false")
        .bind(r.enabled).bind(p).bind(&r.reference.id).bind(r.reference.revision).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(changed == 1, RevisionConflict);
    invalidate_discovery(tx, p, &r.reference.id).await?;
    Ok(load(tx, p, &r.reference.id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("MCP missing."))?)
}
pub async fn discovery(
    tx: &mut Transaction<'_>,
    p: &str,
    id: &str,
) -> anyhow::Result<Option<McpDiscoveryView>> {
    let row: Option<(String, i64, String)> = sqlx::query_as(
        "select server_id,revision,state from mcp_discovery_intents where principal_id=$1 and operation_id=$2",
    )
    .bind(p)
    .bind(id)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?;
    let Some((server, revision, state)) = row else {
        return Ok(None);
    };
    let state = match state.as_str() {
        "pending" => DiscoveryState::Pending,
        "confirmed" => DiscoveryState::Confirmed,
        "unknown" => DiscoveryState::Unknown,
        _ => anyhow::bail!("Invalid discovery state."),
    };
    Ok(Some(McpDiscoveryView {
        operation_id: id.into(),
        reference: McpRef {
            id: server,
            revision,
        },
        state,
    }))
}
/// Unique operation identity is never reused for a network request, even after unknown outcome.
pub async fn claim_discovery(
    tx: &mut Transaction<'_>,
    p: &str,
    r: &DiscoverMcpTools,
) -> anyhow::Result<()> {
    let changed=sqlx::query("insert into mcp_discovery_intents(operation_id,server_id,principal_id,revision,state) select $1,$2,$3,$4,'pending' where not exists(select 1 from mcp_discovery_intents where principal_id=$3 and server_id=$2 and state='pending') on conflict(operation_id) do nothing")
        .bind(&r.operation_id).bind(&r.reference.id).bind(p).bind(r.reference.revision).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(changed == 1, RevisionConflict);
    let changed = sqlx::query("update mcp_server_settings set discovery='\"pending\"' where principal_id=$1 and id=$2 and revision=$3 and deleted=false")
        .bind(p).bind(&r.reference.id).bind(r.reference.revision).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(changed == 1, RevisionConflict);
    Ok(())
}
pub async fn settle_discovery(
    tx: &mut Transaction<'_>,
    p: &str,
    r: &DiscoverMcpTools,
    tools: Option<&[McpToolSummary]>,
) -> anyhow::Result<()> {
    let settled = sqlx::query("update mcp_discovery_intents set state=$1 where operation_id=$2 and principal_id=$3 and server_id=$4 and revision=$5 and state='pending'")
        .bind(if tools.is_some(){"confirmed"}else{"unknown"}).bind(&r.operation_id).bind(p).bind(&r.reference.id).bind(r.reference.revision).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if settled == 0 {
        return Ok(());
    }
    if let Some(tools) = tools {
        let previous = load(tx, p, &r.reference.id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("MCP missing."))?;
        // Changed discovery invalidates admitted schemas, not approvals of retained tools.
        let changed = previous.tools != tools;
        let published = sqlx::query("update mcp_server_settings set tools=$1,discovery='\"confirmed\"',revision=revision+$2 where principal_id=$3 and id=$4 and revision=$5 and deleted=false")
            .bind(serde_json::to_string(tools)?).bind(if changed{1i64}else{0}).bind(p).bind(&r.reference.id).bind(r.reference.revision).execute(&mut **tx.transaction_mut()).await?.rows_affected();
        anyhow::ensure!(published == 1, RevisionConflict);
        super::tool_policy_settings::prune_installed(
            tx,
            p,
            &r.reference.tool_policy_key(""),
            tools
                .iter()
                .map(|tool| r.reference.tool_policy_key(&tool.name)),
        )
        .await?;
    } else {
        sqlx::query("update mcp_server_settings set discovery='\"unknown\"' where principal_id=$1 and id=$2 and revision=$3 and deleted=false")
            .bind(p).bind(&r.reference.id).bind(r.reference.revision).execute(&mut **tx.transaction_mut()).await?;
    }
    Ok(())
}
pub async fn remove(tx: &mut Transaction<'_>, p: &str, r: &McpRef) -> anyhow::Result<()> {
    let changed=sqlx::query("update mcp_server_settings set revision=revision+1,deleted=true,enabled=false,definition='{}',tools='[]' where principal_id=$1 and id=$2 and revision=$3 and deleted=false")
        .bind(p).bind(&r.id).bind(r.revision).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(changed == 1, RevisionConflict);
    super::tool_policy_settings::prune_installed(tx, p, &r.tool_policy_key(""), std::iter::empty())
        .await?;
    invalidate_discovery(tx, p, &r.id).await?;
    Ok(())
}
async fn invalidate_discovery(tx: &mut Transaction<'_>, p: &str, id: &str) -> anyhow::Result<()> {
    sqlx::query("update mcp_discovery_intents set state='unknown' where principal_id=$1 and server_id=$2 and state='pending'")
        .bind(p).bind(id).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}
/// Daemon startup: interrupted discovery is unknown, never relaunched.
pub async fn reconcile(database: &crate::storage::db::Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    sqlx::query("update mcp_discovery_intents set state='unknown' where state='pending'")
        .execute(&mut **tx.transaction_mut())
        .await?;
    sqlx::query(
        "update mcp_server_settings set discovery='\"unknown\"' where discovery='\"pending\"'",
    )
    .execute(&mut **tx.transaction_mut())
    .await?;
    tx.commit().await
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn discovery_never_grants_and_same_id_cannot_replay_after_crash() {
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
        let view = save(
            &mut tx,
            "owner",
            &SaveMcpServer {
                expected_revision: None,
                definition: McpDefinition {
                    id: "m".into(),
                    label: "MCP".into(),
                    transport: McpTransport::StreamableHttp {
                        endpoint: "https://example.test/mcp".into(),
                        bearer: None,
                    },
                },
            },
        )
        .await
        .unwrap();
        assert!(!view.enabled);
        assert!(view.allowed_tools.is_empty());
        let r = DiscoverMcpTools {
            reference: view.reference,
            operation_id: "op".into(),
        };
        claim_discovery(&mut tx, "owner", &r).await.unwrap();
        tx.commit().await.unwrap();
        reconcile(&db).await.unwrap();
        let mut tx = db.write_transaction().await.unwrap();
        assert!(claim_discovery(&mut tx, "owner", &r).await.is_err());
        let r = DiscoverMcpTools {
            operation_id: "op2".into(),
            ..r
        };
        claim_discovery(&mut tx, "owner", &r).await.unwrap();
        let tool = McpToolSummary {
            server_id: "m".into(),
            name: "echo".into(),
            description: "Echo".into(),
            input_schema: serde_json::json!({"type":"object"}),
        };
        settle_discovery(&mut tx, "owner", &r, Some(&[tool]))
            .await
            .unwrap();
        let view = load(&mut tx, "owner", "m").await.unwrap().unwrap();
        assert!(view.allowed_tools.is_empty());
        assert_eq!(view.reference.revision, 2);
        assert!(!view.enabled);
        let old = DiscoverMcpTools {
            reference: view.reference.clone(),
            operation_id: "old".into(),
        };
        claim_discovery(&mut tx, "owner", &old).await.unwrap();
        let overlap = DiscoverMcpTools {
            operation_id: "overlap".into(),
            ..old.clone()
        };
        assert!(claim_discovery(&mut tx, "owner", &overlap).await.is_err());
        let disabled = configure(
            &mut tx,
            "owner",
            &ConfigureMcpServer {
                reference: view.reference.clone(),
                policy_revision: view.policy_revision,
                expected_discovery: None,
                enabled: false,
                allowed_tools: vec![],
            },
        )
        .await
        .unwrap();
        assert_eq!(disabled.discovery, DiscoveryState::Unknown);
        assert_eq!(
            discovery(&mut tx, "owner", "old")
                .await
                .unwrap()
                .unwrap()
                .state,
            DiscoveryState::Unknown
        );
        let enabled = configure(
            &mut tx,
            "owner",
            &ConfigureMcpServer {
                reference: disabled.reference,
                policy_revision: disabled.policy_revision,
                expected_discovery: None,
                enabled: true,
                allowed_tools: vec![],
            },
        )
        .await
        .unwrap();
        let new = DiscoverMcpTools {
            reference: enabled.reference,
            operation_id: "new".into(),
        };
        claim_discovery(&mut tx, "owner", &new).await.unwrap();
        settle_discovery(&mut tx, "owner", &new, Some(&view.tools))
            .await
            .unwrap();
        settle_discovery(&mut tx, "owner", &old, None)
            .await
            .unwrap();
        assert_eq!(
            load(&mut tx, "owner", "m")
                .await
                .unwrap()
                .unwrap()
                .discovery,
            DiscoveryState::Confirmed
        );
        tx.commit().await.unwrap();
        let mut tx = db.write_transaction().await.unwrap();
        let current = load(&mut tx, "owner", "m").await.unwrap().unwrap();
        let r = DiscoverMcpTools {
            reference: current.reference,
            operation_id: "superseded".into(),
        };
        claim_discovery(&mut tx, "owner", &r).await.unwrap();
        configure(
            &mut tx,
            "owner",
            &ConfigureMcpServer {
                reference: r.reference.clone(),
                policy_revision: 0,
                expected_discovery: None,
                enabled: false,
                allowed_tools: vec![],
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        // Reconfiguring retired the pending discovery, so its late result
        // publishes nothing.
        let mut tx = db.write_transaction().await.unwrap();
        settle_discovery(&mut tx, "owner", &r, Some(&[]))
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let mut tx = db.transaction().await.unwrap();
        let view = load(&mut tx, "owner", "m").await.unwrap().unwrap();
        assert_eq!(view.discovery, DiscoveryState::Unknown);
        assert_eq!(view.reference.revision, r.reference.revision + 1);
        assert_ne!(
            discovery(&mut tx, "owner", "superseded")
                .await
                .unwrap()
                .unwrap()
                .state,
            DiscoveryState::Confirmed
        );
        tx.commit().await.unwrap();
    }
}
