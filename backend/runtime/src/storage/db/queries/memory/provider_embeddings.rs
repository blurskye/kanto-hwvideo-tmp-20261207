//! Provider consent, authorized memory sources and embedding jobs.
use super::super::settings_context_memory as settings;
use super::original_operations::OriginalConsentUnavailable;
use crate::storage::db::{Database, Transaction};
use kanto_contracts::{
    memory::MemorySettingsSnapshot,
    memory::{ProviderEmbeddingConsent, StoredMemory},
    providers::{metadata::Model, operations::ProviderOperation},
};

#[derive(Clone)]
pub(crate) struct Space {
    pub id: String,
    pub principal: String,
    pub consent: ProviderEmbeddingConsent,
    pub settings_operation: String,
}
#[derive(Clone, sqlx::FromRow)]
pub(crate) struct Request {
    pub id: String,
    pub principal_id: String,
    pub space_id: String,
    pub settings_revision: i64,
    pub job_id: Option<String>,
    pub memory_id: Option<String>,
    pub memory_version: Option<i64>,
    pub run_id: Option<String>,
    pub chat_id: Option<i64>,
    pub state: String,
    pub source_epochs: Option<String>,
}

pub(crate) async fn space_in(tx: &mut Transaction<'_>, id: &str) -> anyhow::Result<Space> {
    let (principal, binding, operation): (String,String,String) = sqlx::query_as("select principal_id,binding_json,settings_operation_id from memory_embedding_spaces where id=$1")
        .bind(id).fetch_one(&mut **tx.transaction_mut()).await?;
    Ok(Space {
        id: id.into(),
        principal,
        consent: serde_json::from_str(&binding)?,
        settings_operation: operation,
    })
}

pub(crate) async fn require_settings_owner(
    tx: &mut Transaction<'_>,
    principal: &str,
    value: &MemorySettingsSnapshot,
) -> anyhow::Result<()> {
    if let Some(binding) = &value.settings.provider_embedding {
        let id = value
            .settings
            .embedding_descriptor
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("Provider space is missing."))?;
        let space = space_in(tx, id).await?;
        anyhow::ensure!(space.principal == principal && space.consent == *binding, "Provider memory Settings belong to another principal; the selecting owner must change them.");
    }
    Ok(())
}

#[derive(Debug)]
pub(crate) struct SelectionUnavailable;
impl std::fmt::Display for SelectionUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The selected embedding account or model is unavailable.")
    }
}
impl std::error::Error for SelectionUnavailable {}

pub(crate) async fn model_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    binding: &ProviderEmbeddingConsent,
) -> anyhow::Result<Model> {
    settings::authorize(tx, principal, None).await?;
    let payload: Option<String> = sqlx::query_scalar("select s.observation from provider_account_scopes s join provider_accounts a on a.id=s.account_id where s.principal_id=$1 and a.id=$2 and a.provider_id=$3 and a.enabled=1 and s.valid=1")
        .bind(principal).bind(&binding.account_id).bind(&binding.provider_id).fetch_optional(&mut **tx.transaction_mut()).await?.flatten();
    let payload = payload.ok_or(SelectionUnavailable)?;
    let observation =
        crate::providers::accounts::observation::Observation::from_persisted(&payload)
            .map_err(|_| SelectionUnavailable)?;
    let model = observation
        .models
        .into_iter()
        .find(|m| {
            m.id == binding.model_id
                && m.protocol == binding.protocol
                && m.supports(ProviderOperation::Embeddings)
        })
        .ok_or(SelectionUnavailable)?;
    Ok(model)
}

/// Called only in the original Settings writer, after its live caller has been
/// captured there. The journal reference cannot be supplied as an authority grant.
pub(crate) async fn select_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    operation: &str,
    value: &MemorySettingsSnapshot,
) -> anyhow::Result<()> {
    let current = settings::captured_settings(tx).await?;
    require_settings_owner(tx, principal, &current).await?;
    let Some(binding) = &value.settings.provider_embedding else {
        anyhow::ensure!(
            value
                .settings
                .embedding_descriptor
                .as_deref()
                .is_none_or(|id| id == crate::memory::embedding::LOCAL_MINILM_ID),
            "Explicit provider embedding consent is required."
        );
        return Ok(());
    };
    let id = crate::memory::embedding::provider::space_id(principal, binding)?;
    anyhow::ensure!(
        value.settings.embedding_descriptor.as_deref() == Some(id.as_str()),
        "Provider embedding selection does not match its consent."
    );
    // Off/File do not use embeddings. Retaining an unchanged selection must
    // not prevent disabling memory after its account has been disconnected.
    if !value.settings.layers.agent && current.settings.provider_embedding.as_ref() == Some(binding)
    {
        return Ok(());
    }
    model_in(tx, principal, binding).await?;
    if current.settings.embedding_descriptor.as_deref() == Some(id.as_str()) {
        return Ok(());
    }
    anyhow::ensure!(
        binding.consented_revision == value.revision + 1,
        "New provider selection requires consent for this Settings revision."
    );
    let captured: bool = sqlx::query_scalar("select exists(select 1 from memory_original_operations where operation_id=$1 and principal_id=$2 and kind='settings' and state='unknown' and original_intent is not null)")
        .bind(operation).bind(principal).fetch_one(&mut **tx.transaction_mut()).await?;
    anyhow::ensure!(captured, "Original Settings caller capture is required.");
    sqlx::query("insert into memory_embedding_spaces(id,principal_id,settings_operation_id,binding_json) values($1,$2,$3,$4)")
        .bind(id).bind(principal).bind(operation).bind(serde_json::to_string(binding)?)
        .execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}

pub(crate) async fn queue_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    value: &MemorySettingsSnapshot,
) -> anyhow::Result<()> {
    if value.settings.layers.agent && value.settings.provider_embedding.is_some() {
        // Rebind only jobs that have never been claimed. A changed setting must
        // never recreate an uncertain/already paid request for the same space.
        sqlx::query("update embedding_jobs set settings_revision=$2 where embedding_space=$1 and state='pending' and not exists(select 1 from memory_embedding_requests r where r.job_id=embedding_jobs.id)")
            .bind(&value.settings.embedding_descriptor).bind(value.revision).execute(&mut **tx.transaction_mut()).await?;
        // Reembedding is limited to owned user records and project/session records
        // with explicit sources. Every source is reauthorized at claim and send.
        sqlx::query("insert or ignore into embedding_jobs(id,memory_id,memory_version,embedding_space,action,state) select 'provider_reembed_'||m.id||'_'||m.version||'_'||$1||'_'||$3,m.id,m.version,$1,'upsert','pending' from memory_versions m join memory_embedding_source_principals owned on owned.memory_id=m.id and owned.memory_version=m.version and owned.principal_id=$2 join(select id,max(version) version from memory_versions group by id) l on l.id=m.id and l.version=m.version where m.lifecycle='active' and not exists(select 1 from embedding_jobs prior where prior.memory_id=m.id and prior.memory_version=m.version and prior.embedding_space=$1 and prior.action='upsert') and ((m.scope_kind='user' and ((m.bot_scope=0 and m.owner_id=$2) or (m.bot_scope=1 and exists(select 1 from bots b where b.id=m.owner_id and b.principal_id=$2)))) or (m.scope_kind='workspace' and exists(select 1 from project_owners p where p.project_id=m.scope_id and p.principal_id=$2) and not exists(select 1 from project_owners p where p.project_id=m.scope_id and p.principal_id<>$2)) or (m.scope_kind='session' and exists(select 1 from json_each(m.sources_json) j where json_extract(j.value,'$.chat_id')=m.scope_id)))")
            .bind(&value.settings.embedding_descriptor).bind(principal).bind(value.revision).execute(&mut **tx.transaction_mut()).await?;
    }
    Ok(())
}

async fn require_source(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
    version: i64,
) -> anyhow::Result<StoredMemory> {
    let memory = super::load_memory_in(tx, id, None)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Memory source is unavailable."))?;
    anyhow::ensure!(
        memory.version == version as u64
            && memory.lifecycle == kanto_contracts::memory::MemoryLifecycle::Active
            && !memory.sources.is_empty(),
        "Embedding source revision changed."
    );
    let owned: bool=sqlx::query_scalar("select exists(select 1 from memory_embedding_source_principals where memory_id=$1 and memory_version=$2 and principal_id=$3)")
        .bind(id).bind(version).bind(principal).fetch_one(&mut **tx.transaction_mut()).await?;
    anyhow::ensure!(
        owned,
        "This memory revision has no original owned principal proof."
    );
    if memory.scope == kanto_contracts::memory::MemoryScope::User {
        anyhow::ensure!(
            memory.owner_id == principal,
            "Embedding source belongs to another principal."
        );
    }
    for source in &memory.sources {
        anyhow::ensure!(source.chat_id > 0, "Embedding source has no owned chat.");
        settings::authorize(tx, principal, Some(source.chat_id)).await?;
        super::original_operations::require_memory_scope(tx, principal, source.chat_id, &memory)
            .await?;
    }
    Ok(memory)
}

pub(crate) async fn request_in(tx: &mut Transaction<'_>, id: &str) -> anyhow::Result<Request> {
    Ok(sqlx::query_as("select id,principal_id,space_id,settings_revision,job_id,memory_id,memory_version,run_id,chat_id,state,source_epochs from memory_embedding_requests where id=$1").bind(id).fetch_one(&mut **tx.transaction_mut()).await?)
}
/// Same proof at reservation, EVERY physical dispatch, and publication writer.
pub(crate) async fn require_request_in(
    tx: &mut Transaction<'_>,
    id: &str,
    principal: &str,
) -> anyhow::Result<(Request, Space, Model)> {
    let request = request_in(tx, id).await?;
    anyhow::ensure!(
        request.principal_id == principal
            && matches!(request.state.as_str(), "accepted" | "dispatching"),
        "Embedding operation is no longer open."
    );
    let space = space_in(tx, &request.space_id).await?;
    let current = settings::captured_settings(tx).await?;
    require_settings_owner(tx, principal, &current).await?;
    anyhow::ensure!(
        current.revision == request.settings_revision
            && current.settings.layers.agent
            && current.settings.embedding_descriptor.as_deref() == Some(space.id.as_str())
            && current.settings.provider_embedding.as_ref() == Some(&space.consent),
        "Embedding consent or settings changed."
    );
    super::original_operations::require_original_authority_in(
        tx,
        &space.settings_operation,
        principal,
    )
    .await?;
    if let Some(job) = &request.job_id {
        let live: bool = sqlx::query_scalar("select exists(select 1 from embedding_jobs where id=$1 and state='leased' and embedding_space=$2 and settings_revision=$3 and memory_id=$4 and memory_version=$5 and action='upsert')")
            .bind(job).bind(&space.id).bind(current.revision).bind(&request.memory_id).bind(request.memory_version).fetch_one(&mut **tx.transaction_mut()).await?;
        anyhow::ensure!(live, "Embedding job is no longer running.");
        let memory = require_source(
            tx,
            principal,
            request.memory_id.as_deref().unwrap(),
            request.memory_version.unwrap(),
        )
        .await?;
        anyhow::ensure!(
            request.source_epochs.as_deref()
                == Some(source_epochs(tx, principal, &memory).await?.as_str()),
            "Embedding source authority changed after claim."
        );
    } else {
        let run = request
            .run_id
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("Embedding query has no accepted run."))?;
        super::super::runs::original_authority::require_current_run_in(tx, run).await?;
        let live: bool = sqlx::query_scalar("select exists(select 1 from agent_runs where id=$1 and lifecycle_status='running' and cancel_requested_at is null and json_extract(request_json,'$.execution_principal')=$2 and json_extract(request_json,'$.access_scope') in ('auto_review','full_access') and (chat_id=$3 or json_extract(request_json,'$.memory_chat')=$3))")
            .bind(run).bind(principal).bind(request.chat_id).fetch_one(&mut **tx.transaction_mut()).await?;
        anyhow::ensure!(live, "Embedding query run stopped.");
        settings::authorize(tx, principal, request.chat_id).await?;
        let policy: Option<String> = sqlx::query_scalar(
            "select json_extract(request_json,'$.memory_settings') from agent_runs where id=$1",
        )
        .bind(run)
        .fetch_one(&mut **tx.transaction_mut())
        .await?;
        let policy: MemorySettingsSnapshot = serde_json::from_str(
            policy
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("Original memory policy is missing."))?,
        )?;
        anyhow::ensure!(policy == current, "Original query memory policy changed.");
        super::super::tasks::require_dispatch_in(tx, run, false).await?;
    }
    let model = model_in(tx, principal, &space.consent).await?;
    Ok((request, space, model))
}

pub(crate) async fn claim_job(
    database: &Database,
    job: &str,
) -> anyhow::Result<Option<(Request, Space, StoredMemory)>> {
    let mut tx = database.write_transaction().await?;
    let row: Option<(String,String,i64,i64)> = sqlx::query_as("select j.embedding_space,j.memory_id,j.memory_version,j.settings_revision from embedding_jobs j join memory_embedding_spaces s on s.id=j.embedding_space where j.id=$1 and j.state='pending' and j.action='upsert'")
        .bind(job).fetch_optional(&mut **tx.transaction_mut()).await?;
    let Some((space_id, memory_id, version, revision)) = row else {
        return Ok(None);
    };
    let space = space_in(&mut tx, &space_id).await?;
    let current = settings::captured_settings(&mut tx).await?;
    if current.revision != revision
        || !current.settings.layers.agent
        || current.settings.embedding_descriptor.as_deref() != Some(space.id.as_str())
        || current.settings.provider_embedding.as_ref() != Some(&space.consent)
    {
        return Ok(None);
    }
    let source = async {
        let memory = require_source(&mut tx, &space.principal, &memory_id, version).await?;
        let epochs = source_epochs(&mut tx, &space.principal, &memory).await?;
        Ok::<_, anyhow::Error>((memory, epochs))
    }
    .await;
    let (memory, epochs) = match source {
        Ok(source) => source,
        Err(error) if error.is::<sqlx::Error>() => return Err(error),
        Err(_) => {
            sqlx::query("update embedding_jobs set state='failed',error='Memory source is no longer authorized; no provider request was sent.' where id=$1 and state='pending'")
                .bind(job)
                .execute(&mut **tx.transaction_mut())
                .await?;
            tx.commit().await?;
            return Ok(None);
        }
    };
    let id = format!("memory-embedding-{}", uuid::Uuid::new_v4());
    sqlx::query("update embedding_jobs set state='leased',attempts=attempts+1 where id=$1 and state='pending'").bind(job).execute(&mut **tx.transaction_mut()).await?;
    sqlx::query("insert into memory_embedding_requests(id,principal_id,space_id,settings_revision,job_id,memory_id,memory_version,state,created_at,source_epochs) values($1,$2,$3,$4,$5,$6,$7,'accepted',$8,$9)")
        .bind(&id).bind(&space.principal).bind(&space.id).bind(revision).bind(job).bind(memory_id).bind(version).bind(crate::providers::usage_reporting::now()).bind(epochs).execute(&mut **tx.transaction_mut()).await?;
    let request = match require_request_in(&mut tx, &id, &space.principal).await {
        Ok((request, _, _)) => request,
        Err(error)
            if error.is::<OriginalConsentUnavailable>() || error.is::<SelectionUnavailable>() =>
        {
            // The request is still accepted, so no provider call was sent.
            settle_in(&mut tx, &id, "failed").await?;
            tx.commit().await?;
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    tx.commit().await?;
    Ok(Some((request, space, memory)))
}

pub(crate) async fn claim_query(
    database: &Database,
    principal: &str,
    space: &str,
    run: &str,
    chat: i64,
    operation: &str,
) -> anyhow::Result<Request> {
    let mut tx = database.write_transaction().await?;
    let current = settings::captured_settings(&mut tx).await?;
    let id = format!(
        "memory-embedding-{}",
        uuid::Uuid::new_v5(
            &uuid::Uuid::NAMESPACE_URL,
            format!("{principal}:{run}:{operation}").as_bytes()
        )
    );
    sqlx::query("insert into memory_embedding_requests(id,principal_id,space_id,settings_revision,run_id,chat_id,state,created_at) values($1,$2,$3,$4,$5,$6,'accepted',$7)")
        .bind(&id).bind(principal).bind(space).bind(current.revision).bind(run).bind(chat).bind(crate::providers::usage_reporting::now()).execute(&mut **tx.transaction_mut()).await?;
    let (request, _, _) = require_request_in(&mut tx, &id, principal).await?;
    tx.commit().await?;
    Ok(request)
}
pub(crate) async fn pending(database: &Database, limit: usize) -> anyhow::Result<Vec<String>> {
    Ok(sqlx::query_scalar("select j.id from embedding_jobs j join memory_embedding_spaces s on s.id=j.embedding_space join memory_versions m on m.id=j.memory_id and m.version=j.memory_version join memory_embedding_source_principals owned on owned.memory_id=m.id and owned.memory_version=m.version and owned.principal_id=s.principal_id join memory_settings p on p.id=1 and p.embedding_descriptor=s.id and p.revision=j.settings_revision and p.agent_enabled=1 where j.state='pending' and j.action='upsert' and m.lifecycle='active' and not exists(select 1 from memory_versions later where later.id=m.id and later.version>m.version) order by j.created_at,j.id limit $1")
        .bind(limit as i64).fetch_all(database.pool()).await?)
}
pub(crate) async fn dispatch_in(
    tx: &mut Transaction<'_>,
    id: &str,
    principal: &str,
) -> anyhow::Result<()> {
    require_request_in(tx, id, principal).await?;
    // One physical embeddings POST. A second dispatch, even from the same client,
    // is refused; redirects/retries cannot spend twice.
    let changed = sqlx::query(
        "update memory_embedding_requests set state='dispatching' where id=$1 and state='accepted'",
    )
    .bind(id)
    .execute(&mut **tx.transaction_mut())
    .await?
    .rows_affected();
    anyhow::ensure!(
        changed == 1,
        "Embedding request has already dispatched; reconcile instead of replaying."
    );
    Ok(())
}
pub(crate) async fn settle_in(
    tx: &mut Transaction<'_>,
    id: &str,
    state: &str,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        matches!(state, "completed" | "failed" | "unknown"),
        "Invalid embedding outcome."
    );
    sqlx::query("update embedding_jobs set state=case when $2='completed' then 'committed' else $2 end,vector_generation=case when $2='completed' then $1 else null end,error=case when $2='unknown' then 'Provider outcome unknown; not retried.' when $2='failed' then 'Embedding failed; text search remains available.' else null end where id=(select job_id from memory_embedding_requests where id=$1) and state='leased'")
        .bind(id).bind(state).execute(&mut **tx.transaction_mut()).await?;
    sqlx::query("update memory_embedding_requests set state=$2 where id=$1 and state in ('accepted','dispatching')").bind(id).bind(state).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}
pub(crate) async fn published(
    database: &Database,
    principal: &str,
    space: &str,
    id: &str,
    version: u64,
) -> anyhow::Result<bool> {
    let mut tx = database.transaction().await?;
    let visible = require_source(&mut tx, principal, id, version as i64)
        .await
        .is_ok();
    let published = has_publication_in(&mut tx, principal, space, id, version).await?;
    tx.rollback().await?;
    Ok(visible && published)
}

/// Check the durable publication, even when the source is no longer visible.
pub(crate) async fn has_publication_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    space: &str,
    id: &str,
    version: u64,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from embedding_jobs j join memory_embedding_requests r on r.id=j.vector_generation where j.memory_id=$1 and j.memory_version=$2 and j.embedding_space=$3 and j.state='committed' and r.state='completed' and r.principal_id=$4)")
        .bind(id).bind(version as i64).bind(space).bind(principal).fetch_one(&mut **tx.transaction_mut()).await?)
}

pub(crate) async fn recover(database: &Database) -> anyhow::Result<u64> {
    let mut tx = database.write_transaction().await?;
    let count = sqlx::query("update embedding_jobs set state=case when exists(select 1 from memory_embedding_requests r where r.job_id=embedding_jobs.id and r.state='dispatching') then 'unknown' else 'failed' end,error='Runtime stopped; provider operation was not replayed.' where state='leased' and exists(select 1 from memory_embedding_spaces s where s.id=embedding_jobs.embedding_space)").execute(&mut **tx.transaction_mut()).await?.rows_affected();
    sqlx::query("update memory_embedding_requests set state=case state when 'dispatching' then 'unknown' else 'failed' end where state in ('accepted','dispatching')").execute(&mut **tx.transaction_mut()).await?;
    tx.commit().await?;
    Ok(count)
}

pub(crate) async fn record_source_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    memory: &StoredMemory,
) -> anyhow::Result<()> {
    sqlx::query("insert or ignore into memory_embedding_source_principals(memory_id,memory_version,principal_id) values($1,$2,$3)")
        .bind(&memory.id).bind(memory.version as i64).bind(principal).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}

async fn source_epochs(
    tx: &mut Transaction<'_>,
    principal: &str,
    memory: &StoredMemory,
) -> anyhow::Result<String> {
    let mut epochs = std::collections::BTreeMap::new();
    for source in &memory.sources {
        let epoch = super::original_operations::scope_epoch(tx, principal, Some(source.chat_id))
            .await?
            .ok_or_else(|| anyhow::anyhow!("Embedding source authority epoch is unavailable."))?;
        epochs.insert(source.chat_id, epoch);
    }
    Ok(serde_json::to_string(&epochs)?)
}

#[derive(sqlx::FromRow)]
pub(crate) struct Deletion {
    pub id: String,
    pub embedding_space: String,
    pub memory_id: String,
    pub memory_version: i64,
    pub binding_json: Vec<u8>,
}

const ERASURE_RETRY_SECONDS: i64 = 3600;

pub(crate) async fn deletions(database: &Database, limit: usize) -> anyhow::Result<Vec<Deletion>> {
    let retry_before = i64::try_from(crate::storage::unix_timestamp()?)? - ERASURE_RETRY_SECONDS;
    // New jobs have SQLite timestamps; attempted jobs store Unix seconds.
    Ok(sqlx::query_as(
        "select j.id,j.embedding_space,j.memory_id,j.memory_version,
                cast(s.binding_json as blob) as binding_json
         from embedding_jobs j join memory_embedding_spaces s on s.id=j.embedding_space
         where j.action='delete'
           and (j.state='pending' or (j.state='failed' and cast(j.updated_at as integer)<=$2))
         order by case when j.state='failed' then cast(j.updated_at as integer)+$3
                       else coalesce(unixepoch(j.updated_at),cast(j.updated_at as integer))
                  end,j.id
         limit $1",
    )
    .bind(limit as i64)
    .bind(retry_before)
    .bind(ERASURE_RETRY_SECONDS)
    .fetch_all(database.pool())
    .await?)
}

pub(crate) async fn finish_deletion(
    database: &Database,
    id: &str,
    erased: bool,
) -> anyhow::Result<()> {
    let now = crate::storage::unix_timestamp()?.to_string();
    // Failed erasures stay visible and retry slowly, without shielding other memories.
    sqlx::query("update embedding_jobs set state=case when $2 then 'committed' when attempts>=2 then 'failed' else 'pending' end,attempts=min(attempts+1,3),error=case when $2 then null else 'Could not erase old memory vectors.' end,updated_at=$3 where id=$1 and action='delete' and state in ('pending','failed')")
        .bind(id).bind(erased).bind(now).execute(database.pool()).await?;
    Ok(())
}
