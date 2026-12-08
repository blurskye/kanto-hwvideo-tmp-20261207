//! Immutable bundle custody and revisioned enablement are one SQLite transition.
use crate::storage::db::Transaction;
use kanto_contracts::{
    events::{AppEvent, ChangeDomain},
    extension_settings::*,
    extensions::{InstalledExtensionSummary, ToolContribution},
};
pub struct Record {
    pub view: ExtensionView,
    pub bundle: ExtensionBundle,
}
type Row = (String, i64, Vec<u8>, String, bool, bool);
fn decode(
    row: Row,
    versions: Vec<i64>,
    policy: &kanto_contracts::tools::policy::ToolPolicyView,
) -> anyhow::Result<Record> {
    let bundle: ExtensionBundle = serde_json::from_slice(&row.2)?;
    let (name, version, kind, available_tools) = match &bundle {
        ExtensionBundle::Wasm { manifest, .. } => (
            manifest.name.clone(),
            manifest.version.clone(),
            ExtensionKind::Wasm,
            manifest
                .contributes
                .tools
                .iter()
                .map(|t| t.id.clone())
                .collect(),
        ),
        ExtensionBundle::Instructions { name, version, .. } => (
            name.clone(),
            version.clone(),
            ExtensionKind::Instructions,
            vec![],
        ),
    };
    let available_tools: Vec<String> = available_tools;
    let allowed_tools = available_tools
        .iter()
        .filter(|tool| policy.policy.approval(&tool_key(&row.0, tool)).is_on())
        .cloned()
        .collect();
    Ok(Record {
        view: ExtensionView {
            reference: ExtensionRef {
                id: row.0,
                revision: row.1,
            },
            name,
            version,
            kind,
            enabled: row.4,
            policy_revision: policy.revision,
            allowed_tools,
            instructions_granted: row.5,
            available_tools,
            digest: row.3,
            versions,
        },
        bundle,
    })
}
pub async fn load(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<Record>> {
    let row:Option<Row>=sqlx::query_as("select id,revision,bundle,digest,enabled,instructions_granted from installed_extension_settings where principal_id=$1 and id=$2 and deleted=false")
        .bind(principal).bind(id).fetch_optional(&mut **tx.transaction_mut()).await?;
    match row {
        Some(row) => {
            let versions=sqlx::query_scalar("select revision from installed_extension_versions where id=$1 order by revision desc limit 32").bind(&row.0).fetch_all(&mut **tx.transaction_mut()).await?;
            let policy = super::tool_policy_settings::load(tx, principal).await?;
            Ok(Some(decode(row, versions, &policy)?))
        }
        None => Ok(None),
    }
}
pub(crate) async fn instruction_selection_current(
    tx: &mut Transaction<'_>,
    principal: &str,
    references: &[&ExtensionRef],
) -> anyhow::Result<bool> {
    let count: i64 = sqlx::query_scalar(
        "select count(*)
         from json_each($2) r
         join installed_extension_settings e
           on e.id=json_extract(r.value, '$.id')
          and e.revision=json_extract(r.value, '$.revision')
         where e.principal_id=$1 and e.deleted=false and e.enabled=true
           and e.instructions_granted=true
           and json_extract(cast(e.bundle as text), '$.kind')='instructions'",
    )
    .bind(principal)
    .bind(serde_json::to_string(references)?)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    Ok(count == references.len() as i64)
}

pub async fn instruction_texts(
    tx: &mut Transaction<'_>,
    principal: &str,
    references: &[ExtensionRef],
) -> anyhow::Result<Vec<String>> {
    let encoded: Vec<String> = sqlx::query_scalar(
        "select cast(e.bundle as text) -> '$.text'
         from json_each($2) r
         join installed_extension_settings e
           on e.id=json_extract(r.value, '$.id')
          and e.revision=json_extract(r.value, '$.revision')
         where e.principal_id=$1 and e.deleted=false and e.enabled=true
           and e.instructions_granted=true
           and json_extract(cast(e.bundle as text), '$.kind')='instructions'
         order by r.key",
    )
    .bind(principal)
    .bind(serde_json::to_string(references)?)
    .fetch_all(&mut **tx.transaction_mut())
    .await?;
    encoded
        .into_iter()
        .map(|text| Ok(serde_json::from_str(&text)?))
        .collect()
}

const GRANTED_TOOLS: &str = "select e.id,t.key as tool_index,t.value as tool
    from (select id,cast(bundle as text) bundle_text from installed_extension_settings
          where principal_id=$1 and enabled=true and deleted=false) e
    join json_each(e.bundle_text,'$.manifest.contributes.tools') t
    where exists(select 1 from json_each($2) g where g.value='extension:'||replace(e.id,':','~')||':'||replace(json_extract(t.value,'$.id'),':','~'))";
const MAX_TOOL_BYTES: usize = 16 * 1024 * 1024;

pub(crate) async fn check_tool_bytes(
    tx: &mut Transaction<'_>,
    principal: &str,
) -> anyhow::Result<()> {
    let policy = super::tool_policy_settings::load(tx, principal).await?;
    let active = super::tool_policy_settings::active_installed(&policy.policy);
    let mut sql = sqlx::QueryBuilder::new(format!(
        "with sizes as (
            select id,sum(length(cast(tool as blob))) as tool_bytes from ({GRANTED_TOOLS}) group by id
        )
        select coalesce(sum(s.tool_bytes
            + length(cast(json_extract(cast(e.bundle as text),'$.manifest.name') as blob))
            + coalesce(length(cast(json_extract(cast(e.bundle as text),'$.manifest.description') as blob)),0)
        ),0) from sizes s join installed_extension_settings e on e.id=s.id"
    ));
    let bytes: i64 = sql
        .build_query_scalar()
        .bind(principal)
        .bind(serde_json::to_string(&active)?)
        .fetch_one(&mut **tx.transaction_mut())
        .await?;
    anyhow::ensure!(
        bytes <= MAX_TOOL_BYTES as i64,
        "Granted extension tools exceed the metadata limit."
    );
    Ok(())
}

pub(crate) struct GrantedExtension {
    pub reference: ExtensionRef,
    pub name: String,
    pub description: Option<String>,
    pub tools: Vec<ToolContribution>,
}

pub(crate) async fn allowed_tools(
    tx: &mut Transaction<'_>,
    principal: &str,
    active: &[&str],
) -> anyhow::Result<Vec<GrantedExtension>> {
    use futures_util::TryStreamExt;
    let mut sql = sqlx::QueryBuilder::new(format!(
        "with selected as (
            {GRANTED_TOOLS}
            order by e.id,t.key limit 257
        ), numbered as (
            select *,row_number() over(partition by id order by tool_index) as ordinal from selected
        )
        select t.id,e.revision,
            case when t.ordinal=1 then json_extract(cast(e.bundle as text),'$.manifest.name') end,
            case when t.ordinal=1 then json_extract(cast(e.bundle as text),'$.manifest.description') end,
            t.tool
        from numbered t join installed_extension_settings e on e.id=t.id
        order by t.id,t.tool_index"
    ));
    let mut rows = sql
        .build_query_as::<(String, i64, Option<String>, Option<String>, String)>()
        .bind(principal)
        .bind(serde_json::to_string(active)?)
        .fetch(&mut **tx.transaction_mut());
    let mut bytes = 0;
    let mut count = 0;
    let mut extensions = Vec::<GrantedExtension>::new();
    while let Some((id, revision, name, description, tool)) = rows.try_next().await? {
        bytes += tool.len();
        if let Some(name) = name {
            bytes += name.len() + description.as_ref().map_or(0, String::len);
            extensions.push(GrantedExtension {
                reference: ExtensionRef {
                    id: id.clone(),
                    revision,
                },
                name,
                description,
                tools: Vec::new(),
            });
        }
        count += 1;
        anyhow::ensure!(
            count <= 256 && bytes <= MAX_TOOL_BYTES,
            "Granted extension tools exceed the admission limit."
        );
        let extension = extensions
            .last_mut()
            .filter(|extension| extension.reference.id == id)
            .ok_or_else(|| anyhow::anyhow!("Granted extension manifest is missing a name."))?;
        extension.tools.push(serde_json::from_str(&tool)?);
    }
    Ok(extensions)
}

pub async fn manifests(
    tx: &mut Transaction<'_>,
    principal: &str,
) -> anyhow::Result<Vec<InstalledExtensionSummary>> {
    let summaries: Vec<(String, String, String, Option<String>)> = sqlx::query_as("select id,substr(coalesce(json_extract(cast(bundle as text),'$.manifest.name'),json_extract(cast(bundle as text),'$.name')),1,128),substr(coalesce(json_extract(cast(bundle as text),'$.manifest.version'),json_extract(cast(bundle as text),'$.version')),1,64),substr(json_extract(cast(bundle as text),'$.manifest.description'),1,128) from installed_extension_settings where principal_id=$1 and deleted=false order by id limit 1000")
        .bind(principal).fetch_all(&mut **tx.transaction_mut()).await?;
    Ok(summaries
        .into_iter()
        .map(
            |(id, name, version, description)| InstalledExtensionSummary {
                id,
                name,
                version,
                description,
            },
        )
        .collect())
}
pub async fn list(
    tx: &mut Transaction<'_>,
    principal: &str,
    after: &str,
) -> anyhow::Result<ExtensionPage> {
    type ViewRow = (
        String,
        i64,
        String,
        String,
        String,
        bool,
        bool,
        bool,
        String,
    );
    let mut rows: Vec<ViewRow> = sqlx::query_as("select id,revision,digest,
        coalesce(json_extract(body,'$.manifest.name'),json_extract(body,'$.name')),
        coalesce(json_extract(body,'$.manifest.version'),json_extract(body,'$.version')),enabled,instructions_granted,
        json_extract(body,'$.kind')='wasm',
        (select json_group_array(json_extract(value,'$.id')) from json_each(body,'$.manifest.contributes.tools'))
        from (select id,revision,digest,enabled,instructions_granted,cast(bundle as text) body
              from installed_extension_settings where principal_id=$1 and deleted=false and id>$2 order by id limit 101)
        order by id")
        .bind(principal).bind(after).fetch_all(&mut **tx.transaction_mut()).await?;
    let mut more = rows.len() > 100;
    rows.truncate(100);
    let ids = rows.iter().map(|r| r.0.as_str()).collect::<Vec<_>>();
    let version_rows:Vec<(String,i64)>=sqlx::query_as("select id,revision from (select v.id as id,v.revision as revision,row_number() over(partition by v.id order by v.revision desc) as rn from installed_extension_versions v join installed_extension_settings e on e.id=v.id where e.principal_id=$1 and e.deleted=false and e.id in (select value from json_each($2))) where rn<=32 order by id,revision desc")
        .bind(principal).bind(serde_json::to_string(&ids)?).fetch_all(&mut **tx.transaction_mut()).await?;
    let mut versions = std::collections::BTreeMap::<String, Vec<i64>>::new();
    for (id, revision) in version_rows {
        versions.entry(id).or_default().push(revision);
    }
    let mut items = Vec::new();
    let mut bytes = 0;
    let policy = super::tool_policy_settings::load(tx, principal).await?;
    for (id, revision, digest, name, version, enabled, instructions_granted, wasm, tools) in rows {
        let available_tools: Vec<String> = serde_json::from_str(&tools)?;
        let allowed_tools = available_tools
            .iter()
            .filter(|tool| policy.policy.approval(&tool_key(&id, tool)).is_on())
            .cloned()
            .collect();
        let view = ExtensionView {
            versions: versions.remove(&id).unwrap_or_default(),
            reference: ExtensionRef { id, revision },
            kind: if wasm {
                ExtensionKind::Wasm
            } else {
                ExtensionKind::Instructions
            },
            name,
            version,
            enabled,
            policy_revision: policy.revision,
            allowed_tools,
            instructions_granted,
            available_tools,
            digest,
        };
        bytes += serde_json::to_vec(&view)?.len() + 1;
        if bytes > MAX_EXTENSION_PAGE_BYTES - 4096 {
            more = true;
            break;
        }
        items.push(view);
    }
    let next_after = if more {
        items.last().map(|r| r.reference.id.clone())
    } else {
        None
    };
    Ok(ExtensionPage { items, next_after })
}
pub async fn install(
    tx: &mut Transaction<'_>,
    principal: &str,
    request: &InstallExtension,
    digest: &str,
) -> anyhow::Result<ExtensionView> {
    let current = load(tx, principal, request.bundle.id()).await?;
    anyhow::ensure!(
        current.as_ref().map(|r| r.view.reference.revision) == request.expected_revision,
        crate::extensions::settings::Failure::Conflict
    );
    if current.is_none() {
        let installed: i64 = sqlx::query_scalar("select count(*) from installed_extension_settings where principal_id=$1 and deleted=false")
            .bind(principal).fetch_one(&mut **tx.transaction_mut()).await?;
        anyhow::ensure!(
            installed < 1000,
            "Too many installed extensions; remove an unused extension first."
        );
    }
    let rev = request
        .expected_revision
        .unwrap_or(0)
        .checked_add(1)
        .ok_or_else(|| anyhow::anyhow!("Extension revision exhausted."))?;
    let bytes = serde_json::to_vec(&request.bundle)?;
    let changed=sqlx::query("insert into installed_extension_settings(id,principal_id,revision,bundle,digest) values($1,$2,$3,$4,$5) on conflict(id) do update set revision=installed_extension_settings.revision+1,bundle=excluded.bundle,digest=excluded.digest,instructions_granted=case when json_extract(cast(excluded.bundle as text),'$.kind')='instructions' and json_extract(case when json_valid(cast(installed_extension_settings.bundle as text)) then cast(installed_extension_settings.bundle as text) end,'$.kind')='instructions' then instructions_granted else false end,deleted=false where installed_extension_settings.principal_id=$2 and ((installed_extension_settings.revision=$6 and installed_extension_settings.deleted=false) or ($6=0 and installed_extension_settings.deleted=true))")
        .bind(request.bundle.id()).bind(principal).bind(rev).bind(&bytes).bind(digest).bind(request.expected_revision.unwrap_or(0)).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(changed == 1, crate::extensions::settings::Failure::Conflict);
    let keep = match &request.bundle {
        ExtensionBundle::Wasm { manifest, .. } => manifest
            .contributes
            .tools
            .iter()
            .map(|tool| tool_key(&manifest.id, &tool.id))
            .collect(),
        ExtensionBundle::Instructions { .. } => Vec::new(),
    };
    super::tool_policy_settings::prune_installed(
        tx,
        principal,
        &tool_key(request.bundle.id(), ""),
        keep,
    )
    .await?;
    let actual_revision = load(tx, principal, request.bundle.id())
        .await?
        .ok_or_else(|| anyhow::anyhow!("Extension missing."))?
        .view
        .reference
        .revision;
    sqlx::query(
        "insert into installed_extension_versions(id,revision,bundle,digest) values($1,$2,$3,$4)",
    )
    .bind(request.bundle.id())
    .bind(actual_revision)
    .bind(bytes)
    .bind(digest)
    .execute(&mut **tx.transaction_mut())
    .await?;
    // Keep the newest rollback candidates, at most eight versions and 64 MiB.
    sqlx::query(
        "delete from installed_extension_versions where id=$1 and revision in (
             select revision from (
                 select revision,
                        row_number() over (order by revision desc) as position,
                        sum(length(bundle)) over (order by revision desc) as total_bytes
                 from installed_extension_versions where id=$1
             ) where position > 8 or total_bytes > 67108864
         )",
    )
    .bind(request.bundle.id())
    .execute(&mut **tx.transaction_mut())
    .await?;
    let view = load(tx, principal, request.bundle.id())
        .await?
        .ok_or_else(|| anyhow::anyhow!("Extension missing."))?
        .view;
    tx.publish(
        principal,
        AppEvent::DataChanged {
            domain: ChangeDomain::Extensions,
        },
    );
    Ok(view)
}
pub async fn configure(
    tx: &mut Transaction<'_>,
    principal: &str,
    r: &ConfigureExtension,
) -> anyhow::Result<ExtensionView> {
    let changed=sqlx::query("update installed_extension_settings set revision=revision+1,enabled=$1,instructions_granted=$2 where principal_id=$3 and id=$4 and revision=$5 and deleted=false")
        .bind(r.enabled).bind(r.instructions_granted).bind(principal).bind(&r.reference.id).bind(r.reference.revision).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(changed == 1, crate::extensions::settings::Failure::Conflict);
    let view = load(tx, principal, &r.reference.id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Extension missing."))?
        .view;
    tx.publish(
        principal,
        AppEvent::DataChanged {
            domain: ChangeDomain::Extensions,
        },
    );
    Ok(view)
}
pub async fn require_revision(
    tx: &mut Transaction<'_>,
    principal: &str,
    reference: &ExtensionRef,
) -> anyhow::Result<()> {
    use crate::extensions::settings::Failure;
    let current: Option<i64> = sqlx::query_scalar(
        "select revision from installed_extension_settings
         where principal_id=$1 and id=$2 and deleted=false",
    )
    .bind(principal)
    .bind(&reference.id)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?;
    anyhow::ensure!(
        current.ok_or(Failure::NotFound)? == reference.revision,
        Failure::Conflict
    );
    Ok(())
}

pub async fn version_page(
    tx: &mut Transaction<'_>,
    principal: &str,
    r: &ExtensionRef,
    before: i64,
) -> anyhow::Result<ExtensionVersionPage> {
    let revisions:Vec<i64>=sqlx::query_scalar("select v.revision from installed_extension_versions v join installed_extension_settings e on e.id=v.id where e.principal_id=$1 and e.id=$2 and e.revision=$3 and e.deleted=false and v.revision<$4 order by v.revision desc limit 101")
        .bind(principal).bind(&r.id).bind(r.revision).bind(before).fetch_all(&mut **tx.transaction_mut()).await?;
    let more = revisions.len() > 100;
    let revisions = revisions.into_iter().take(100).collect::<Vec<_>>();
    let next_before = if more {
        revisions.last().copied()
    } else {
        None
    };
    Ok(ExtensionVersionPage {
        reference: r.clone(),
        revisions,
        next_before,
    })
}
pub async fn version(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
    revision: i64,
) -> anyhow::Result<(Vec<u8>, String)> {
    Ok(sqlx::query_as("select v.bundle,v.digest from installed_extension_versions v join installed_extension_settings e on e.id=v.id where e.principal_id=$1 and e.deleted=false and v.id=$2 and v.revision=$3")
        .bind(principal).bind(id).bind(revision).fetch_optional(&mut **tx.transaction_mut()).await?
        .ok_or(crate::extensions::settings::Failure::NotFound)?)
}
pub async fn uninstall(
    tx: &mut Transaction<'_>,
    principal: &str,
    r: &ExtensionRef,
) -> anyhow::Result<()> {
    let changed=sqlx::query("update installed_extension_settings set revision=revision+1,deleted=true,enabled=false,instructions_granted=false,bundle=x'' where principal_id=$1 and id=$2 and revision=$3 and deleted=false")
        .bind(principal).bind(&r.id).bind(r.revision).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(changed == 1, crate::extensions::settings::Failure::Conflict);
    sqlx::query("delete from installed_extension_versions where id=$1")
        .bind(&r.id)
        .execute(&mut **tx.transaction_mut())
        .await?;
    super::tool_policy_settings::prune_installed(
        tx,
        principal,
        &r.tool_policy_key(""),
        std::iter::empty(),
    )
    .await?;
    tx.publish(
        principal,
        AppEvent::DataChanged {
            domain: ChangeDomain::Extensions,
        },
    );
    Ok(())
}
#[cfg(test)]
pub(crate) async fn fixture() -> DatabaseFixture {
    let db = crate::storage::db::Database::connect("sqlite::memory:")
        .await
        .unwrap();
    crate::storage::db::migrations::canonical::migrate(&db)
        .await
        .unwrap();
    super::configuration::create_table(&db).await.unwrap();
    for (id, name) in [("owner", "owner"), ("other", "other")] {
        sqlx::query("insert into users values($1,$2,'admin',true,1,1)")
            .bind(id)
            .bind(name)
            .execute(db.pool())
            .await
            .unwrap();
    }
    DatabaseFixture(db)
}
#[cfg(test)]
pub(crate) struct DatabaseFixture(pub crate::storage::db::Database);
#[cfg(test)]
impl DatabaseFixture {
    pub async fn revoke(&self, id: &str) {
        sqlx::query("update users set enabled=false where id=$1")
            .bind(id)
            .execute(self.0.pool())
            .await
            .unwrap();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn disabled_instruction_text_does_not_count_against_inventory_reads() {
        let fixture = fixture().await;
        let mut tx = fixture.0.write_transaction().await.unwrap();
        for number in 0..17 {
            install(
                &mut tx,
                "owner",
                &InstallExtension {
                    expected_revision: None,
                    bundle: ExtensionBundle::Instructions {
                        id: format!("rules-{number}"),
                        name: "Rules".into(),
                        version: "1".into(),
                        text: "a".repeat(1024 * 1024),
                    },
                },
                "fixture-digest",
            )
            .await
            .unwrap();
        }
        assert_eq!(manifests(&mut tx, "owner").await.unwrap().len(), 17);
        let page = list(&mut tx, "owner", "").await.unwrap();
        assert_eq!(page.items.len(), 17);
        assert!(page.items.iter().all(|item| !item.enabled));
        assert!(allowed_tools(&mut tx, "owner", &[])
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn extension_changes_wait_for_commit_and_coalesce() {
        let f = fixture().await;
        let mut events = f.0.signals().subscribe();
        for commit in [false, true] {
            let mut tx = f.0.write_transaction().await.unwrap();
            for revision in [None, Some(1)] {
                install(
                    &mut tx,
                    "owner",
                    &InstallExtension {
                        expected_revision: revision,
                        bundle: ExtensionBundle::Instructions {
                            id: "rules".into(),
                            name: "Rules".into(),
                            version: "1".into(),
                            text: "Private instructions".into(),
                        },
                    },
                    "digest",
                )
                .await
                .unwrap();
            }
            assert!(events.try_recv().is_err());
            if commit {
                tx.commit().await.unwrap();
                let event = events.try_recv().unwrap();
                assert_eq!(event.principal, "owner");
                assert_eq!(
                    event.event,
                    AppEvent::DataChanged {
                        domain: ChangeDomain::Extensions
                    }
                );
            } else {
                tx.rollback().await.unwrap();
            }
            assert!(events.try_recv().is_err());
        }
    }

    #[tokio::test]
    async fn disabled_instruction_bodies_do_not_block_inventory_reads() {
        let f = fixture().await;
        let mut tx = f.0.write_transaction().await.unwrap();
        for index in 0..3 {
            let bundle = ExtensionBundle::Instructions {
                id: format!("rules-{index}"),
                name: "Rules".into(),
                version: "1".into(),
                // Each byte serializes to six; together the valid bodies exceed 16 MiB.
                text: "\0".repeat(1024 * 1024),
            };
            crate::extensions::settings::validate_bundle(&bundle).unwrap();
            let request = InstallExtension {
                expected_revision: None,
                bundle,
            };
            install(&mut tx, "owner", &request, "digest").await.unwrap();
        }
        assert_eq!(list(&mut tx, "owner", "").await.unwrap().items.len(), 3);
        assert_eq!(manifests(&mut tx, "owner").await.unwrap().len(), 3);
        assert!(allowed_tools(&mut tx, "owner", &[])
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn version_page_keeps_the_latest_eight_revisions_without_changing_grants() {
        let fixture = fixture().await;
        let mut tx = fixture.0.write_transaction().await.unwrap();
        let mut expected = None;
        let mut reference = ExtensionRef {
            id: "versions".into(),
            revision: 0,
        };
        for number in 1..=134 {
            let request = InstallExtension {
                expected_revision: expected,
                bundle: ExtensionBundle::Instructions {
                    id: "versions".into(),
                    name: "Versions".into(),
                    version: number.to_string(),
                    text: "字\r\n".into(),
                },
            };
            let view = install(&mut tx, "owner", &request, "fixture-digest")
                .await
                .unwrap();
            expected = Some(view.reference.revision);
            reference = view.reference;
        }
        let first = version_page(&mut tx, "owner", &reference, i64::MAX)
            .await
            .unwrap();
        assert_eq!(first.revisions, (127..=134).rev().collect::<Vec<_>>());
        assert!(first.next_before.is_none());
        let row = load(&mut tx, "owner", &reference.id)
            .await
            .unwrap()
            .unwrap();
        assert!(!row.view.enabled);
        assert!(!row.view.instructions_granted);
        tx.commit().await.unwrap();
    }

    #[tokio::test]
    async fn version_page_continues_through_history_saved_before_retention() {
        let fixture = fixture().await;
        let mut tx = fixture.0.write_transaction().await.unwrap();
        let reference = install(
            &mut tx,
            "owner",
            &InstallExtension {
                expected_revision: None,
                bundle: ExtensionBundle::Instructions {
                    id: "versions".into(),
                    name: "Versions".into(),
                    version: "1".into(),
                    text: "Instructions".into(),
                },
            },
            "fixture-digest",
        )
        .await
        .unwrap()
        .reference;

        sqlx::query(
            "with recursive history(revision) as (
                select 2 union all select revision+1 from history where revision<134
            )
            insert into installed_extension_versions(id,revision,bundle,digest)
            select e.id,h.revision,e.bundle,e.digest
            from installed_extension_settings e cross join history h where e.id=$1",
        )
        .bind(&reference.id)
        .execute(&mut **tx.transaction_mut())
        .await
        .unwrap();
        sqlx::query("update installed_extension_settings set revision=134 where id=$1")
            .bind(&reference.id)
            .execute(&mut **tx.transaction_mut())
            .await
            .unwrap();
        let reference = ExtensionRef {
            revision: 134,
            ..reference
        };

        let first = version_page(&mut tx, "owner", &reference, i64::MAX)
            .await
            .unwrap();
        assert_eq!(first.revisions, (35..=134).rev().collect::<Vec<_>>());
        assert_eq!(first.next_before, Some(35));

        let second = version_page(&mut tx, "owner", &reference, first.next_before.unwrap())
            .await
            .unwrap();
        assert_eq!(second.revisions, (1..=34).rev().collect::<Vec<_>>());
        assert!(second.next_before.is_none());
        let row = load(&mut tx, "owner", &reference.id)
            .await
            .unwrap()
            .unwrap();
        assert!(!row.view.enabled);
        assert!(!row.view.instructions_granted);
        tx.commit().await.unwrap();
    }

    #[tokio::test]
    async fn installation_custody_rollback_update_revoke_and_cross_owner_isolation() {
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
        let bundle = ExtensionBundle::Instructions {
            id: "rules".into(),
            name: "Rules".into(),
            version: "1".into(),
            text: "文\r\n🦀\n".into(),
        };
        let request = InstallExtension {
            expected_revision: None,
            bundle: bundle.clone(),
        };
        let mut tx = db.write_transaction().await.unwrap();
        install(&mut tx, "owner", &request, "digest").await.unwrap();
        tx.rollback().await.unwrap();
        let mut tx = db.write_transaction().await.unwrap();
        assert!(load(&mut tx, "owner", "rules").await.unwrap().is_none());
        let view = install(&mut tx, "owner", &request, "digest").await.unwrap();
        assert!(!view.enabled);
        assert!(!view.instructions_granted);
        assert!(load(&mut tx, "other", "rules").await.unwrap().is_none());
        let enabled = configure(
            &mut tx,
            "owner",
            &ConfigureExtension {
                reference: view.reference,
                policy_revision: view.policy_revision,
                enabled: true,
                allowed_tools: vec![],
                instructions_granted: true,
            },
        )
        .await
        .unwrap();
        let updated = install(
            &mut tx,
            "owner",
            &InstallExtension {
                expected_revision: Some(enabled.reference.revision),
                bundle: bundle.clone(),
            },
            "digest",
        )
        .await
        .unwrap();
        assert!(updated.enabled);
        assert!(updated.instructions_granted);
        let (bytes, _) = version(&mut tx, "owner", "rules", 1).await.unwrap();
        assert_eq!(
            serde_json::from_slice::<ExtensionBundle>(&bytes).unwrap(),
            bundle
        );
        assert!(configure(
            &mut tx,
            "owner",
            &ConfigureExtension {
                reference: enabled.reference,
                policy_revision: enabled.policy_revision,
                enabled: true,
                allowed_tools: vec![],
                instructions_granted: true
            }
        )
        .await
        .is_err());
        uninstall(&mut tx, "owner", &updated.reference)
            .await
            .unwrap();
        assert!(load(&mut tx, "owner", "rules").await.unwrap().is_none());
        let reinstalled = install(&mut tx, "owner", &request, "digest").await.unwrap();
        assert!(reinstalled.reference.revision > updated.reference.revision);
        assert!(!reinstalled.enabled);
        assert!(!reinstalled.instructions_granted);
        tx.commit().await.unwrap();
    }
}
