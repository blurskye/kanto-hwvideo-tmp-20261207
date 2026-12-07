//! Scoped memory preferences and inspection; production SQL stays in this corner.
use super::memory as records;
use crate::storage::db::{Database, Transaction};
use kanto_contracts::{
    memory::{MemoryIndexState, MemoryPage, MemorySettingsSnapshot},
    memory::{MemoryLayers, MemoryScope, MemorySettings, StoredMemory},
};

// Ownership of the chat aliased as c, also checked for provider embedding sources.
macro_rules! owns_memory_chat {
    ($principal:literal) => {
        concat!(
            "not exists(select 1 from project_owners p where p.project_id=c.project_id and p.principal_id<>", $principal, ")",
            " and not exists(select 1 from chat_bots cb where cb.chat_id=c.id and not exists(select 1 from bots b where b.id=cb.bot_id and b.principal_id=", $principal, "))",
            " and not exists(with recursive attempts(id) as (",
            "select coalesce(r.root_run_id,r.id) from agent_runs r where r.chat_id=c.id",
            " union select r.previous_run_id from agent_runs r join attempts a on r.id=a.id where r.previous_run_id is not null",
            " union select r.id from agent_runs r join attempts a on r.previous_run_id=a.id",
            ") select 1 from task_executions t join attempts a on a.id=t.run_id where t.principal_id<>", $principal, ")"
        )
    };
}
pub(super) use owns_memory_chat;

pub(crate) async fn authorize(
    tx: &mut Transaction<'_>,
    principal: &str,
    chat: Option<i64>,
) -> anyhow::Result<()> {
    let conn = tx.transaction_mut();
    let admin: bool = sqlx::query_scalar(
        "select exists(select 1 from users where id=$1 and enabled=true and role='admin')",
    )
    .bind(principal)
    .fetch_one(&mut **conn)
    .await?;
    anyhow::ensure!(admin, "Memory principal is no longer authorized.");
    // Chat 0 means no chat: only the user's own memories are visible, so there is no
    // chat or project ownership to check.
    if let Some(chat) = chat.filter(|chat| *chat != 0) {
        anyhow::ensure!(chat > 0, "Choose a saved chat.");
        let allowed: bool = sqlx::query_scalar(concat!(
            "select exists(select 1 from chats c where c.id=$1 and ",
            owns_memory_chat!("$2"),
            ")"
        ))
        .bind(chat)
        .bind(principal)
        .fetch_one(&mut **conn)
        .await?;
        anyhow::ensure!(allowed, "Memory chat/project ownership is not authorized.");
    }
    Ok(())
}

pub(crate) async fn chat_bot_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    chat: i64,
) -> anyhow::Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "select min(b.id) from chat_bots cb join bots b on b.id=cb.bot_id where cb.chat_id=$1 having count(*)=1 and min(b.principal_id)=$2",
    )
    .bind(chat)
    .bind(principal)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?)
}

pub(crate) async fn single_chat_bot(
    database: &Database,
    principal: &str,
    chat: i64,
) -> anyhow::Result<Option<String>> {
    let mut tx = database.transaction().await?;
    let bot = chat_bot_in(&mut tx, principal, chat).await?;
    tx.commit().await?;
    Ok(bot)
}

pub(super) async fn owns_chat_bot_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    chat: i64,
    bot: &str,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from chat_bots cb join bots b on b.id=cb.bot_id where cb.chat_id=$1 and b.id=$2 and b.principal_id=$3)",
    )
    .bind(chat)
    .bind(bot)
    .bind(principal)
    .fetch_one(&mut **tx.transaction_mut())
    .await?)
}

pub(crate) async fn owns_chat_bot(
    database: &Database,
    principal: &str,
    chat: i64,
    bot: &str,
) -> anyhow::Result<bool> {
    let mut tx = database.transaction().await?;
    let owned = owns_chat_bot_in(&mut tx, principal, chat, bot).await?;
    tx.commit().await?;
    Ok(owned)
}

pub(crate) async fn knowledge_count(database: &Database, principal: &str) -> anyhow::Result<u64> {
    let mut tx = database.transaction().await?;
    authorize(&mut tx, principal, None).await?;
    let count: i64 = sqlx::query_scalar(
        "select count(*) from memory_versions m where m.lifecycle='active' and m.version=(select max(v.version) from memory_versions v where v.id=m.id)
         and m.scope_kind='user' and ((m.bot_scope=0 and m.owner_id=$1)
         or (m.bot_scope=1 and exists(select 1 from bots b where b.id=m.owner_id and b.principal_id=$1)))",
    ).bind(principal).fetch_one(&mut **tx.transaction_mut()).await?;
    tx.commit().await?;
    Ok(count.try_into()?)
}

pub(crate) async fn settings(
    database: &Database,
    principal: &str,
) -> anyhow::Result<MemorySettingsSnapshot> {
    let mut tx = database.transaction().await?;
    authorize(&mut tx, principal, None).await?;
    let result = captured_settings(&mut tx).await?;
    super::memory::provider_embeddings::require_settings_owner(&mut tx, principal, &result).await?;
    tx.commit().await?;
    Ok(result)
}
/// The singleton settings row: revision, two layer switches, agent model and embedding selection.
type SettingsRow = (
    i64,
    bool,
    bool,
    Option<String>,
    Option<String>,
    Option<String>,
);

pub(crate) async fn captured_settings(
    tx: &mut Transaction<'_>,
) -> anyhow::Result<MemorySettingsSnapshot> {
    let conn = tx.transaction_mut();
    let row: Option<SettingsRow> = sqlx::query_as("select revision,file_enabled,agent_enabled,agent_model,embedding_descriptor,provider_embedding from memory_settings where id=1").fetch_optional(&mut **conn).await?;
    row.map(decode_settings).transpose().map(|v| {
        v.unwrap_or(MemorySettingsSnapshot {
            revision: 0,
            settings: MemorySettings::default(),
        })
    })
}
fn decode_settings(
    (revision, file, agent, agent_model, embedding_descriptor, provider_embedding): SettingsRow,
) -> anyhow::Result<MemorySettingsSnapshot> {
    Ok(MemorySettingsSnapshot {
        revision,
        settings: MemorySettings {
            layers: MemoryLayers { file, agent },
            agent_model: agent_model
                .map(|value| serde_json::from_str(&value))
                .transpose()?,
            embedding_descriptor,
            provider_embedding: provider_embedding
                .map(|v| serde_json::from_str(&v))
                .transpose()?,
        },
    })
}
/// Unauthorized read for the background embedding worker. It never exposes
/// records; it only reports the selected settings revision.
pub(crate) async fn current(database: &Database) -> anyhow::Result<MemorySettingsSnapshot> {
    let mut tx = database.transaction().await?;
    let result = captured_settings(&mut tx).await?;
    tx.commit().await?;
    Ok(result)
}
#[derive(Debug)]
pub(crate) struct CapturedMemoryPolicyChanged;

impl std::fmt::Display for CapturedMemoryPolicyChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Captured memory policy changed; no replacement policy.")
    }
}
impl std::error::Error for CapturedMemoryPolicyChanged {}

pub(crate) async fn require_captured_settings(
    tx: &mut Transaction<'_>,
    expected: &MemorySettingsSnapshot,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        captured_settings(tx).await? == *expected,
        CapturedMemoryPolicyChanged
    );
    Ok(())
}
/// SAME run acceptance writer; caller supplies verified admitted human identity.
/// No supported non-admin/sealed connector memory grant is invented.
pub(crate) async fn capture_for_admission(
    tx: &mut Transaction<'_>,
    principal: &str,
    chat: i64,
) -> anyhow::Result<Option<MemorySettingsSnapshot>> {
    let admin: bool = sqlx::query_scalar(
        "select exists(select 1 from users where id=$1 and enabled=true and role='admin')",
    )
    .bind(principal)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    if !admin {
        return Ok(None);
    }
    authorize(tx, principal, Some(chat)).await?;
    let value = captured_settings(tx).await?;
    if super::memory::provider_embeddings::require_settings_owner(tx, principal, &value)
        .await
        .is_err()
    {
        return Ok(None);
    }
    Ok(Some(value))
}

pub(crate) async fn save_settings(
    database: &Database,
    principal: &str,
    value: &MemorySettingsSnapshot,
) -> anyhow::Result<MemorySettingsSnapshot> {
    anyhow::ensure!(
        value.revision >= 0 && value.revision < i64::MAX,
        "Invalid memory revision."
    );
    let mut tx = database.write_transaction().await?;
    authorize(&mut tx, principal, None).await?;
    anyhow::ensure!(
        value.settings.provider_embedding.is_none(),
        "Provider embeddings require explicit consent through the original Settings operation."
    );
    let current = captured_settings(&mut tx).await?;
    super::memory::provider_embeddings::require_settings_owner(&mut tx, principal, &current)
        .await?;
    let result = save_settings_in(&mut tx, value).await?;
    tx.commit().await?;
    Ok(result)
}

/// Participates in the original caller's writer; never commits independently.
pub(crate) async fn save_settings_in(
    tx: &mut Transaction<'_>,
    value: &MemorySettingsSnapshot,
) -> anyhow::Result<MemorySettingsSnapshot> {
    anyhow::ensure!(
        value.revision >= 0 && value.revision < i64::MAX,
        "Invalid memory revision."
    );
    let conn = tx.transaction_mut();
    let s = &value.settings;
    let agent_model = s
        .agent_model
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    let changed = sqlx::query("insert into memory_settings(id,revision,file_enabled,agent_enabled,agent_model,embedding_descriptor,provider_embedding) select 1,$1,$2,$3,$4,$5,$7 where $6=0 or exists(select 1 from memory_settings where id=1 and revision=$6) on conflict(id) do update set revision=$1,file_enabled=$2,agent_enabled=$3,agent_model=$4,embedding_descriptor=$5,provider_embedding=$7,updated_at=current_timestamp where memory_settings.revision=$6")
        .bind(value.revision + 1).bind(s.layers.file).bind(s.layers.agent).bind(agent_model).bind(&s.embedding_descriptor).bind(value.revision).bind(s.provider_embedding.as_ref().map(serde_json::to_string).transpose()?).execute(&mut **conn).await?.rows_affected();
    anyhow::ensure!(
        changed == 1,
        "Memory settings changed; retained edits were not saved."
    );
    if s.layers.agent {
        if let Some(space) = &s.embedding_descriptor {
            if s.provider_embedding.is_none() {
                sqlx::query("insert or ignore into embedding_jobs(id,memory_id,memory_version,embedding_space,action,state) select 'reembed_'||m.id||'_'||m.version||'_'||$1,m.id,m.version,$1,'upsert','pending' from memory_versions m join(select id,max(version) version from memory_versions group by id)latest on latest.id=m.id and latest.version=m.version where m.lifecycle='active' and not exists(select 1 from embedding_jobs j where j.memory_id=m.id and j.memory_version=m.version and j.embedding_space=$1 and j.action='upsert')").bind(space).execute(&mut **conn).await?;
            }
        }
    }
    Ok(MemorySettingsSnapshot {
        revision: value.revision + 1,
        settings: s.clone(),
    })
}

pub(crate) async fn inspect(
    database: &Database,
    principal: &str,
    chat: i64,
    query: &str,
    after: Option<&str>,
    limit: usize,
) -> anyhow::Result<MemoryPage> {
    anyhow::ensure!(
        (1..=100).contains(&limit)
            && query.len() <= kanto_contracts::memory::MAX_QUERY_BYTES
            && after.is_none_or(|v| v.len() <= 200),
        "Memory inspection exceeds bounds."
    );
    let mut tx = database.transaction().await?;
    authorize(&mut tx, principal, Some(chat)).await?;
    let candidates =
        records::page_visible_in(&mut tx, principal, chat, query, after, limit + 1).await?;
    tx.commit().await?;

    // Leave room below the client's 4 MiB unary response cap for the page
    // envelope and transport metadata; count JSON bytes, not raw text bytes.
    const RECORD_BYTES: usize = 4 * 1024 * 1024 - 1024;
    let mut bytes = 0;
    let mut records = Vec::new();
    for record in candidates {
        if records.len() == limit {
            return Ok(MemoryPage {
                records,
                more: true,
            });
        }
        bytes += serde_json::to_vec(&record)?.len() + 1;
        if bytes > RECORD_BYTES {
            anyhow::ensure!(!records.is_empty(), "Memory record exceeds the page size.");
            return Ok(MemoryPage {
                records,
                more: true,
            });
        }
        records.push(record);
    }
    Ok(MemoryPage {
        records,
        more: false,
    })
}

// Shared by the no-chat keyword search, embedding search, recall and forget.
macro_rules! scoped_facts {
    () => {
        "with facts as (
            select m.id, m.version, case
                when m.bot_scope=1 then 'bot:' || m.owner_id
                when m.scope_kind='workspace' then 'project:' || m.scope_id
                else 'you' end as scope,
                m.folder,m.content,m.title,m.applies_when,coalesce(unixepoch(m.updated_at),0) as at
            from memory_versions m
            where m.lifecycle='active'
              and m.version=(select max(v.version) from memory_versions v where v.id=m.id)
              and (
                (m.scope_kind='user' and m.bot_scope=0 and m.owner_id=$1)
                or (m.bot_scope=1 and exists(select 1 from bots b where b.id=m.owner_id and b.principal_id=$1))
                or (m.scope_kind='workspace' and exists(select 1 from project_owners o where o.project_id=m.scope_id and o.principal_id=$1))
              )
        ) "
    };
}

pub(crate) const KNOWLEDGE_PAGE_SIZE: usize = 50;

pub(crate) fn valid_knowledge_scope(scope: &str) -> bool {
    scope == "you"
        || scope
            .strip_prefix("bot:")
            .is_some_and(crate::runs::admission::valid_selection_id)
        || scope.strip_prefix("project:").is_some_and(|id| {
            id.parse::<i64>()
                .is_ok_and(|n| n > 0 && n.to_string() == id)
        })
}

type FactRow = (String, u64, String, String, String, i64);

fn fact(
    (id, version, scope, folder, text, at): FactRow,
) -> (kanto_contracts::memory::MemoryFact, u64) {
    (
        kanto_contracts::memory::MemoryFact {
            id,
            scope,
            path: folder
                .split('/')
                .filter(|part| !part.is_empty())
                .map(str::to_owned)
                .collect(),
            text,
            at,
        },
        version,
    )
}

pub(crate) async fn scoped_knowledge_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    scope: Option<&str>,
    query: &str,
    after: Option<&str>,
) -> anyhow::Result<Vec<(kanto_contracts::memory::MemoryFact, u64)>> {
    anyhow::ensure!(
        query.len() <= kanto_contracts::memory::MAX_QUERY_BYTES
            && after.is_none_or(|value| value.len() <= 200)
            && scope.is_none_or(valid_knowledge_scope),
        "Invalid memory search scope or bounds."
    );
    let rows: Vec<(String, i64, String, String, String, i64)> = sqlx::query_as(concat!(
        scoped_facts!(),
        "select id,version,scope,folder,content,at from facts
         where ($2 is null or scope=$2) and ($3 is null or id>$3)
           and ($4='' or instr(unicode_lower(title || ' ' || folder || ' ' || content || ' ' || coalesce(applies_when,'')),unicode_lower($4))>0)
         order by id limit $5"
    ))
    .bind(principal)
    .bind(scope)
    .bind(after)
    .bind(query)
    .bind((KNOWLEDGE_PAGE_SIZE + 1) as i64)
    .fetch_all(&mut **tx.transaction_mut())
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, version, scope, folder, text, at)| {
            fact((id, version as u64, scope, folder, text, at))
        })
        .collect())
}

pub(crate) async fn knowledge_versions_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    scope: Option<&str>,
) -> anyhow::Result<Vec<(String, u64)>> {
    let rows: Vec<(String, i64)> = sqlx::query_as(concat!(
        scoped_facts!(),
        "select id,version from facts where $2 is null or scope=$2"
    ))
    .bind(principal)
    .bind(scope)
    .fetch_all(&mut **tx.transaction_mut())
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, version)| (id, version as u64))
        .collect())
}

pub(crate) async fn knowledge_fact_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    scope: Option<&str>,
    id: &str,
) -> anyhow::Result<Option<(kanto_contracts::memory::MemoryFact, u64)>> {
    let row: Option<(String, i64, String, String, String, i64)> = sqlx::query_as(concat!(
        scoped_facts!(),
        "select id,version,scope,folder,content,at from facts
         where ($2 is null or scope=$2) and id=$3"
    ))
    .bind(principal)
    .bind(scope)
    .bind(id)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?;
    Ok(row.map(|(id, version, scope, folder, text, at)| {
        fact((id, version as u64, scope, folder, text, at))
    }))
}

pub(crate) async fn owns_memory_project_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: i64,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from project_owners where principal_id=$1 and project_id=$2)",
    )
    .bind(principal)
    .bind(id)
    .fetch_one(&mut **tx.transaction_mut())
    .await?)
}

/// Search the principal's agent knowledge, independent of open chats.
pub(crate) async fn search_knowledge(
    database: &Database,
    principal: &str,
    scope: Option<&str>,
    query: &str,
    after: Option<&str>,
) -> anyhow::Result<kanto_contracts::memory::MemoryFactPage> {
    let mut tx = database.transaction().await?;
    authorize(&mut tx, principal, None).await?;
    let rows = scoped_knowledge_in(&mut tx, principal, scope, query, after).await?;
    tx.commit().await?;
    Ok(knowledge_page(rows))
}

pub(crate) fn knowledge_page(
    mut rows: Vec<(kanto_contracts::memory::MemoryFact, u64)>,
) -> kanto_contracts::memory::MemoryFactPage {
    let more = rows.len() > KNOWLEDGE_PAGE_SIZE;
    rows.truncate(KNOWLEDGE_PAGE_SIZE);
    let next_after = more.then(|| rows[KNOWLEDGE_PAGE_SIZE - 1].0.id.clone());
    let facts = rows.into_iter().map(|(fact, _)| fact).collect();
    kanto_contracts::memory::MemoryFactPage { facts, next_after }
}

/// Index status for one chat's memories, or every memory the principal owns.
pub(crate) async fn index_state(
    database: &Database,
    principal: &str,
    chat: Option<i64>,
) -> anyhow::Result<MemoryIndexState> {
    let mut tx = database.transaction().await?;
    authorize(&mut tx, principal, chat).await?;
    let rows = records::index_counts_visible_in(&mut tx, principal, chat).await?;
    let mut result = MemoryIndexState {
        unknown: 0,
        pending: 0,
        leased: 0,
        failed: 0,
        committed: 0,
    };
    for (state, count) in rows {
        let count = count.try_into()?;
        match state.as_str() {
            "pending" => result.pending = count,
            "unknown" => result.unknown = count,
            "leased" => result.leased = count,
            "failed" => result.failed = count,
            "committed" => result.committed = count,
            _ => anyhow::bail!("Unknown memory index state."),
        }
    }
    tx.commit().await?;
    Ok(result)
}

pub(crate) async fn persist_scoped(
    database: &Database,
    principal: &str,
    chat: i64,
    memory: &StoredMemory,
    mutation: &str,
    hash: &str,
    expected: Option<&MemorySettingsSnapshot>,
) -> anyhow::Result<StoredMemory> {
    let mut tx = database.write_transaction().await?;
    let saved =
        persist_scoped_in(&mut tx, principal, chat, memory, mutation, hash, expected).await?;
    tx.commit().await?;
    Ok(saved)
}
async fn persist_scoped_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    chat: i64,
    memory: &StoredMemory,
    mutation: &str,
    hash: &str,
    expected: Option<&MemorySettingsSnapshot>,
) -> anyhow::Result<StoredMemory> {
    authorize(tx, principal, Some(chat)).await?;
    let current = captured_settings(tx).await?;
    super::memory::provider_embeddings::require_settings_owner(tx, principal, &current).await?;
    if let Some(expected) = expected {
        require_captured_settings(tx, expected).await?;
    }
    let scope_matches = match memory.scope {
        MemoryScope::User => memory.owner_id == principal,
        MemoryScope::Bot => memory.scope_id == 0 && owns_chat_bot_in(tx, principal, chat, &memory.owner_id).await?,
        MemoryScope::Session | MemoryScope::Project => {
            sqlx::query_scalar("select exists(select 1 from chats where id=$1 and (($2='session' and $3=id) or ($2='workspace' and $3=project_id)))")
                .bind(chat).bind(memory.scope.as_str()).bind(memory.scope_id).fetch_one(&mut **tx.transaction_mut()).await?
        }
    };
    anyhow::ensure!(
        scope_matches,
        "Memory source scope changed before the writer boundary."
    );
    anyhow::ensure!(
        !super::memory::original_operations::operation_exists_in(tx, mutation).await?,
        crate::memory::service::original::ReferenceConflict
    );
    let saved = super::memory::persist_memory_in(tx, memory, mutation, hash).await?;
    super::memory::provider_embeddings::record_source_in(tx, principal, &saved).await?;
    Ok(saved)
}

/// Actual native tool consumer supplies the accepted run/lifecycle. Frozen
/// policy/current original session/device and cancellation share THIS writer.
pub(crate) async fn persist_scoped_for_run(
    database: &Database,
    principal: &str,
    chat: i64,
    memory: &StoredMemory,
    mutation: &str,
    hash: &str,
    expected: &MemorySettingsSnapshot,
    run: &str,
    lifecycle: &std::sync::Arc<crate::resources::RuntimeLifecycle>,
) -> anyhow::Result<StoredMemory> {
    anyhow::ensure!(!lifecycle.is_stopping(), "Accepted memory runtime stopped.");
    let mut tx = database.write_transaction().await?;
    require_native_run_in(&mut tx, principal, chat, expected, run).await?;
    let (revision, project): (Option<i64>, Option<String>) = sqlx::query_as("select json_extract(request_json,'$.tool_policy_revision'), json_extract(request_json,'$.project_directory_id') from agent_runs where id=$1")
        .bind(run).fetch_one(&mut **tx.transaction_mut()).await?;
    let policy = super::tool_policy_settings::load(&mut tx, principal).await?;
    anyhow::ensure!(
        policy.revision == revision.unwrap_or(0),
        "Tool permissions changed before memory write."
    );
    crate::policy::settings::intersect(
        &policy.policy,
        "memory",
        &crate::policy::settings::MeasuredEffect {
            project: project.as_deref(),
            path: None,
            program: None,
            host: None,
            path_confined: false,
            program_confined: false,
            network_confined: false,
        },
    )?;
    let saved = persist_scoped_in(
        &mut tx,
        principal,
        chat,
        memory,
        mutation,
        hash,
        Some(expected),
    )
    .await?;
    anyhow::ensure!(
        !lifecycle.is_stopping(),
        "Accepted memory runtime stopped before commit."
    );
    super::runs::original_authority::require_current_run_in(&mut tx, run).await?;
    tx.commit().await?;
    Ok(saved)
}

/// Profile provenance may finish gathering AFTER writer contention. It cannot
/// persist with an old preflight Principal or today's replacement policy.
pub(crate) async fn record_profile_for_run(
    database: &Database,
    principal: &str,
    captured: &crate::conversations::StoredMessage,
    expected: &MemorySettingsSnapshot,
    run: &str,
    lifecycle: &std::sync::Arc<crate::resources::RuntimeLifecycle>,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        !lifecycle.is_stopping()
            && captured.role == "runtime_injection"
            && captured.provider_payload_json.is_none(),
        "Original memory capture owner is unavailable."
    );
    let mut tx = database.write_transaction().await?;
    require_native_run_in(&mut tx, principal, captured.chat_id, expected, run).await?;
    super::conversations::save_message_in(&mut tx, captured).await?;
    anyhow::ensure!(
        !lifecycle.is_stopping(),
        "Original memory runtime stopped before provenance commit."
    );
    require_native_run_in(&mut tx, principal, captured.chat_id, expected, run).await?;
    tx.commit().await
}
async fn require_native_run_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    chat: i64,
    expected: &MemorySettingsSnapshot,
    run: &str,
) -> anyhow::Result<()> {
    super::runs::original_authority::require_current_run_in(tx, run).await?;
    let policy: Option<String> = sqlx::query_scalar("select json_extract(r.request_json,'$.memory_settings') from agent_runs r join agent_runs root on root.id=coalesce(r.root_run_id,r.id) where r.id=$1 and (r.chat_id=$2 or json_extract(r.request_json,'$.memory_chat')=$2) and r.lifecycle_status=$3 and (root.lifecycle_status=$3 or (r.id<>root.id and root.lifecycle_status='completed')) and r.cancel_requested_at is null and root.cancel_requested_at is null and json_extract(r.request_json,'$.execution_principal')=$4")
        .bind(run).bind(chat).bind(kanto_contracts::runs::RunLifecycleState::Running.as_str()).bind(principal)
        .fetch_optional(&mut **tx.transaction_mut()).await?.flatten();
    let policy: MemorySettingsSnapshot =
        serde_json::from_str(policy.as_deref().ok_or_else(|| {
            anyhow::anyhow!("Original running memory policy is missing or cancelled.")
        })?)?;
    anyhow::ensure!(
        policy == *expected,
        "Original memory policy is disabled or changed."
    );
    authorize(tx, principal, Some(chat)).await?;
    require_captured_settings(tx, expected).await
}

pub(crate) async fn initialization(
    database: &Database,
    principal: &str,
    operation: &str,
) -> anyhow::Result<kanto_contracts::memory::EmbeddingInitialization> {
    let mut tx = database.transaction().await?;
    authorize(&mut tx, principal, None).await?;
    let row: (String, String, Option<String>) = sqlx::query_as("select descriptor_id,state,download_progress from memory_embedding_initializations where operation_id=$1 and principal_id=$2").bind(operation).bind(principal).fetch_one(&mut **tx.transaction_mut()).await?;
    tx.commit().await?;
    Ok(kanto_contracts::memory::EmbeddingInitialization {
        operation_id: operation.into(),
        descriptor_id: row.0,
        download: row.2.as_deref().map(serde_json::from_str).transpose()?,
        state: kanto_contracts::memory::EmbeddingInitializationState::from_stored(&row.1)
            .ok_or_else(|| anyhow::anyhow!("Unknown embedding initialization state."))?,
    })
}
pub(crate) async fn report_embedding_download(
    database: &Database,
    caller: &crate::identity::caller::AuthenticatedCaller,
    operation: &str,
    progress: &kanto_contracts::memory::EmbeddingDownloadProgress,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    let changed = sqlx::query(
        "update memory_embedding_initializations as i set download_progress=$3
        where i.operation_id=$1 and i.principal_id=$2 and i.state='running'
        and exists(select 1 from memory_settings s where s.id=1 and s.revision=i.settings_revision
          and s.embedding_descriptor=i.descriptor_id and s.agent_enabled=1)",
    )
    .bind(operation)
    .bind(caller.principal().user_id())
    .bind(serde_json::to_string(progress)?)
    .execute(&mut **tx.transaction_mut())
    .await?
    .rows_affected();
    anyhow::ensure!(changed == 1, "Embedding settings changed during download.");
    tx.commit().await
}

#[derive(Debug)]
pub struct EmbeddingRevisionConflict;
impl std::fmt::Display for EmbeddingRevisionConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Save and observe the selected embedding revision before initialization.")
    }
}
impl std::error::Error for EmbeddingRevisionConflict {}

pub(crate) async fn claim_initialization(
    database: &Database,
    principal: &str,
    operation: &str,
    revision: i64,
    descriptor: &str,
) -> anyhow::Result<bool> {
    anyhow::ensure!(
        !operation.is_empty() && operation.len() <= 200,
        "Invalid embedding operation identity."
    );
    let mut tx = database.write_transaction().await?;
    authorize(&mut tx, principal, None).await?;
    let conn = tx.transaction_mut();
    let old: Option<(String, String, i64)> = sqlx::query_as("select principal_id,descriptor_id,settings_revision from memory_embedding_initializations where operation_id=$1").bind(operation).fetch_optional(&mut **conn).await?;
    if let Some(old) = old {
        anyhow::ensure!(
            old == (principal.into(), descriptor.into(), revision),
            "Embedding operation identity was already used for different intent."
        );
        tx.commit().await?;
        return Ok(false);
    }
    let selected: bool = sqlx::query_scalar("select exists(select 1 from memory_settings where id=1 and revision=$1 and embedding_descriptor=$2 and agent_enabled=1)").bind(revision).bind(descriptor).fetch_one(&mut **conn).await?;
    if !selected {
        return Err(EmbeddingRevisionConflict.into());
    }
    sqlx::query("insert into memory_embedding_initializations(operation_id,principal_id,descriptor_id,settings_revision,state) values($1,$2,$3,$4,'accepted')").bind(operation).bind(principal).bind(descriptor).bind(revision).execute(&mut **conn).await?;
    tx.commit().await?;
    Ok(true)
}
pub(crate) async fn start_initialization(
    database: &Database,
    principal: &str,
    operation: &str,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    authorize(&mut tx, principal, None).await?;
    let changed = sqlx::query("update memory_embedding_initializations set state='running' where operation_id=$1 and principal_id=$2 and state='accepted' and exists(select 1 from memory_settings s where s.id=1 and s.revision=memory_embedding_initializations.settings_revision and s.embedding_descriptor=memory_embedding_initializations.descriptor_id and s.agent_enabled=1)").bind(operation).bind(principal).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(changed == 1, "Embedding settings changed before effect.");
    tx.commit().await?;
    Ok(())
}
pub(crate) async fn require_running_initialization(
    database: &Database,
    principal: &str,
    operation: &str,
) -> anyhow::Result<()> {
    let mut tx = database.transaction().await?;
    authorize(&mut tx, principal, None).await?;
    let current: bool = sqlx::query_scalar("select exists(select 1 from memory_embedding_initializations i join memory_settings s on s.id=1 and s.revision=i.settings_revision and s.embedding_descriptor=i.descriptor_id and s.agent_enabled=1 where i.operation_id=$1 and i.principal_id=$2 and i.state='running')")
        .bind(operation)
        .bind(principal)
        .fetch_one(&mut **tx.transaction_mut())
        .await?;
    anyhow::ensure!(current, "Embedding settings changed before effect.");
    tx.commit().await
}

/// Runs at startup, when nothing of the previous process is still running. An
/// initialization cut off by a restart failed: its downloads are idempotent GETs,
/// and a retry reuses an installed model if the install had finished. Outcomes an
/// earlier restart left `unknown` are settled the same way, or they would hold the
/// descriptor's single initialization slot forever.
pub(crate) async fn recover_initializations(database: &Database) -> anyhow::Result<u64> {
    Ok(sqlx::query("update memory_embedding_initializations set state='failed' where state in ('accepted','running','unknown')").execute(database.pool()).await?.rows_affected())
}
pub(crate) async fn settle_initialization_in(
    tx: &mut Transaction<'_>,
    operation: &str,
    state: &str,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        matches!(state, "completed" | "failed" | "unknown"),
        "Invalid initialization outcome."
    );
    sqlx::query("update memory_embedding_initializations set state=$2 where operation_id=$1 and state in ('accepted','running','unknown')")
        .bind(operation).bind(state).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}

#[cfg(test)]
mod tests;
