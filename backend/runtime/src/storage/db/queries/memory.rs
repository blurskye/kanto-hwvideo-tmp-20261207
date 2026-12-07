//! Memory storage: the baseline schema, versioned records, visibility and search
//! reads, mutation replay and embedding jobs. Settings live in
//! `settings_context_memory`, which owns the revision checks.
use super::settings_context_memory::owns_memory_chat;
use crate::memory::{parse_memory_kind, parse_memory_lifecycle, parse_memory_scope};
use crate::storage::{db::Database, unix_timestamp};
use kanto_contracts::memory::{MemoryLifecycle, MemoryScope, StoredMemory};

pub(crate) mod original_operations;
pub(crate) mod provider_embeddings;

/// Columns of every memory read, in the order `MemoryRow` decodes them.
macro_rules! memory_columns {
    () => {
        "m.id,m.version,case when m.bot_scope=1 then 'bot' else m.scope_kind end as scope_kind,m.scope_id,m.owner_id,m.title,m.folder,m.kind,m.applies_when,m.content,m.pinned,m.lifecycle,m.provenance_json,m.sources_json,m.desired_embedding_space,m.updated_at"
    };
}

/// Joins each record to its latest version.
macro_rules! latest_version {
    () => {
        "join (select id,max(version) version from memory_versions group by id) latest on latest.id=m.id and latest.version=m.version"
    };
}

/// What one principal's chat can see: its user-scope memories, this chat's session
/// and its project. `$1` is the principal and `$2` the chat.
macro_rules! visible_to_chat {
    () => {
        "((m.scope_kind='user' and m.bot_scope=0 and m.owner_id=$1)
          or (m.bot_scope=1 and exists(select 1 from chat_bots cb join bots b on b.id=cb.bot_id where cb.chat_id=$2 and b.id=m.owner_id and b.principal_id=$1)) or (m.scope_kind='session' and m.scope_id=$2) or (m.scope_kind='workspace' and m.scope_id=(select project_id from chats where id=$2)))"
    };
}

/// Every memory one principal owns: its user-scope memories, its bots', and the
/// sessions and projects it may open. `$1` is the principal.
macro_rules! owned_by_principal {
    () => {
        concat!(
            "((m.scope_kind='user' and m.bot_scope=0 and m.owner_id=$1)
          or (m.bot_scope=1 and exists(select 1 from bots b where b.id=m.owner_id and b.principal_id=$1))
          or (m.scope_kind='session' and exists(select 1 from chats c where c.id=m.scope_id and ",
            owns_memory_chat!("$1"),
            "))
          or (m.scope_kind='workspace' and exists(select 1 from projects p where p.id=m.scope_id and not exists(select 1 from project_owners o where o.project_id=p.id and o.principal_id<>$1))))"
        )
    };
}

/// What one chat can see when `$2` names a chat, or everything the principal
/// owns when `$2` is null.
macro_rules! memory_scope {
    () => {
        concat!(
            "(case when $2 is null then ",
            owned_by_principal!(),
            " else ",
            visible_to_chat!(),
            " end)"
        )
    };
}

/// Case-insensitive text match of a query over title, folder, when and content.
/// `$3` is the query; an empty query matches everything.
macro_rules! text_matches {
    () => {
        "($3='' or instr(unicode_lower(m.title),unicode_lower($3))>0 or instr(unicode_lower(m.folder),unicode_lower($3))>0 or instr(unicode_lower(coalesce(m.applies_when,'')),unicode_lower($3))>0 or instr(unicode_lower(m.content),unicode_lower($3))>0)"
    };
}

const LOAD_MEMORY: &str = concat!(
    "select ",
    memory_columns!(),
    " from memory_versions m where m.id=$1 and ($2 is null or m.version=$2) order by m.version desc limit 1"
);
const LIST_VISIBLE: &str = concat!(
    "select ",
    memory_columns!(),
    " from memory_versions m ",
    latest_version!(),
    " where m.lifecycle='active' and ",
    visible_to_chat!(),
    " and ($3=0 or m.pinned=1) order by case m.scope_kind when 'user' then 0 when 'workspace' then 1 else 2 end, m.updated_at desc, m.id limit $4"
);
const VISIBLE_SUBFOLDERS: &str = concat!(
    "with children as (select substr(tail,1,instr(tail||'/','/')-1) as child from (",
    "select substr(m.folder,length($3)+1) as tail from memory_versions m ",
    latest_version!(),
    " where m.lifecycle='active' and ",
    visible_to_chat!(),
    " and ($3='' or instr(m.folder,$3)=1)",
    ") where tail<>'')",
    " select distinct child from children where ($4 is null or child>$4) order by child limit $5"
);
const LIST_IN_FOLDER: &str = concat!(
    "select ",
    memory_columns!(),
    " from memory_versions m ",
    latest_version!(),
    " where m.lifecycle='active' and ",
    visible_to_chat!(),
    " and m.folder=$3 order by m.updated_at desc, m.id limit $4"
);
const PAGE_VISIBLE: &str = concat!(
    "select ",
    memory_columns!(),
    " from memory_versions m ",
    latest_version!(),
    " where m.lifecycle='active' and ",
    visible_to_chat!(),
    " and ",
    text_matches!(),
    " and ($4 is null or m.id>$4) order by m.id limit $5"
);
/// Where a memory's words are matched: its title, folder, when and content.
macro_rules! search_text {
    () => {
        "unicode_lower(m.title||' '||m.folder||' '||coalesce(m.applies_when,'')||' '||m.content)"
    };
}
/// Whether the memory holds the query word bound at `$n`; an unused slot is NULL.
macro_rules! holds_word {
    ($n:literal) => {
        concat!(
            "($",
            $n,
            " is not null and instr(",
            search_text!(),
            ",unicode_lower(coalesce($",
            $n,
            ",'')))>0)"
        )
    };
}
/// The search read. `$3` is a folder subtree, `$4` the limit, `$5..=$16` the
/// query's words (`MAX_SEARCH_TERMS`, NULL when unused) and `$17` is 1 for a
/// session-only search. Memories that hold any word match; those holding more
/// come first, then the newest.
macro_rules! search_by_words {
    () => {
        concat!(
            "select ",
            memory_columns!(),
            " from memory_versions m ",
            latest_version!(),
            " where m.lifecycle='active' and ",
            visible_to_chat!(),
            " and ($3='' or m.folder=$3 or substr(m.folder,1,length($3)+1)=$3||'/')",
            " and ($17=0 or m.scope_kind='session')",
            " and (",
            holds_word!(5),
            " or ",
            holds_word!(6),
            " or ",
            holds_word!(7),
            " or ",
            holds_word!(8),
            " or ",
            holds_word!(9),
            " or ",
            holds_word!(10),
            " or ",
            holds_word!(11),
            " or ",
            holds_word!(12),
            " or ",
            holds_word!(13),
            " or ",
            holds_word!(14),
            " or ",
            holds_word!(15),
            " or ",
            holds_word!(16),
            ") order by (",
            holds_word!(5),
            " + ",
            holds_word!(6),
            " + ",
            holds_word!(7),
            " + ",
            holds_word!(8),
            " + ",
            holds_word!(9),
            " + ",
            holds_word!(10),
            " + ",
            holds_word!(11),
            " + ",
            holds_word!(12),
            " + ",
            holds_word!(13),
            " + ",
            holds_word!(14),
            " + ",
            holds_word!(15),
            " + ",
            holds_word!(16),
            ") desc, m.updated_at desc, m.id limit $4"
        )
    };
}
/// The search read for an empty query: everything visible, newest first.
const SEARCH_ALL: &str = concat!(
    "select ",
    memory_columns!(),
    " from memory_versions m ",
    latest_version!(),
    " where m.lifecycle='active' and ",
    visible_to_chat!(),
    " and ($3='' or m.folder=$3 or substr(m.folder,1,length($3)+1)=$3||'/')",
    " and ($17=0 or m.scope_kind='session')",
    " order by m.updated_at desc, m.id limit $4"
);
// Only active, visible versions in the subtree can compete for a vector hit.
// Provider vectors also need completed publication and still-owned sources.
const ELIGIBLE_VECTOR_VERSIONS: &str = concat!(
    "select m.id,m.version from memory_versions m ",
    latest_version!(),
    " where m.lifecycle='active' and ",
    visible_to_chat!(),
    " and ($3='' or m.folder=$3 or substr(m.folder,1,length($3)+1)=$3||'/')",
    " and ($4=0 or m.scope_kind='session')",
    " and ($5 is null or ((m.id,m.version) in (",
    "select j.memory_id,j.memory_version from embedding_jobs j",
    " join memory_embedding_requests r on r.id=j.vector_generation",
    " where j.embedding_space=$5 and j.state='committed'",
    " and r.state='completed' and r.principal_id=$1)",
    " and exists(select 1 from memory_embedding_source_principals p",
    " where p.memory_id=m.id and p.memory_version=m.version and p.principal_id=$1)",
    " and json_array_length(m.sources_json)>0",
    " and not exists(select 1 from json_each(m.sources_json) s where not exists(",
    "select 1 from chats c where c.id=json_extract(s.value,'$.chat_id') and c.id>0",
    " and ((m.scope_kind='user' and m.bot_scope=0) or (m.scope_kind='session' and m.scope_id=c.id)
    or (m.bot_scope=1 and exists(select 1 from chat_bots cb where cb.chat_id=c.id and cb.bot_id=m.owner_id))",
    " or (m.scope_kind='workspace' and m.scope_id=c.project_id)) and ",
    owns_memory_chat!("$1"),
    "))))"
);
const SEARCH_BY_WORDS: &str = search_by_words!();
const MAX_SEARCH_TERMS: usize = 12;
const FILLER_WORDS: &[&str] = &[
    "a", "about", "am", "an", "and", "are", "as", "at", "be", "by", "can", "did", "do", "does",
    "for", "i", "in", "is", "it", "its", "know", "me", "my", "of", "on", "or", "tell", "that",
    "the", "this", "to", "was", "what", "which",
];
const INDEX_COUNTS_VISIBLE: &str = concat!(
    "select j.state,count(*) from embedding_jobs j join memory_versions m on m.id=j.memory_id and m.version=j.memory_version ",
    latest_version!(),
    " where m.lifecycle='active' and ",
    memory_scope!(),
    " and j.action='upsert' and j.embedding_space=(select embedding_descriptor from memory_settings where id=1) group by j.state"
);

#[derive(sqlx::FromRow)]
struct MemoryRow {
    id: String,
    version: i64,
    scope_kind: String,
    scope_id: i64,
    owner_id: String,
    title: String,
    folder: String,
    kind: String,
    applies_when: Option<String>,
    content: String,
    pinned: bool,
    lifecycle: String,
    provenance_json: String,
    sources_json: String,
    desired_embedding_space: Option<String>,
    updated_at: String,
}

#[derive(Debug, sqlx::FromRow)]
pub struct EmbeddingJobRow {
    pub id: String,
    pub memory_id: String,
    pub memory_version: i64,
    pub embedding_space: String,
    pub action: String,
    pub folder: String,
    pub applies_when: Option<String>,
    pub title: String,
    pub content: String,
}

pub async fn migrate_memory(database: &Database) -> anyhow::Result<()> {
    crate::storage::db::migrations::memory::migrate(database).await
}

/// Latest or exact version of one record, read outside any writer.
pub async fn load_memory(
    database: &Database,
    id: &str,
    version: Option<u64>,
) -> anyhow::Result<Option<StoredMemory>> {
    let version = version.map(i64::try_from).transpose()?;
    let row: Option<MemoryRow> = sqlx::query_as(LOAD_MEMORY)
        .bind(id)
        .bind(version)
        .fetch_optional(database.pool())
        .await?;
    row.map(decode).transpose()
}
/// Exact historical result read in the original writer/read snapshot.
pub(crate) async fn load_memory_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    id: &str,
    version: Option<u64>,
) -> anyhow::Result<Option<StoredMemory>> {
    let version = version.map(i64::try_from).transpose()?;
    let row: Option<MemoryRow> = sqlx::query_as(LOAD_MEMORY)
        .bind(id)
        .bind(version)
        .fetch_optional(&mut **tx.transaction_mut())
        .await?;
    row.map(decode).transpose()
}

/// SAME original memory writer: version CAS, mutation and embedding queue are
/// committed by the domain with its journal, never by this helper.
pub(crate) async fn persist_memory_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    memory: &StoredMemory,
    mutation: &str,
    hash: &str,
) -> anyhow::Result<StoredMemory> {
    let previous: Option<i64> =
        sqlx::query_scalar("select max(version) from memory_versions where id=$1")
            .bind(&memory.id)
            .fetch_one(&mut **tx.transaction_mut())
            .await?;
    anyhow::ensure!(
        previous.unwrap_or(0).checked_add(1) == Some(i64::try_from(memory.version)?),
        "Memory version changed."
    );
    persist_common_sqlite(tx.transaction_mut(), memory, mutation, hash).await?;
    load_memory_in(tx, &memory.id, Some(memory.version))
        .await?
        .ok_or_else(|| anyhow::anyhow!("Memory result is unavailable."))
}

/// Active latest versions a principal's chat can see. Pinned-only reads feed the
/// run profile; the order is user scope, then project, then session, newest first.
pub(crate) async fn list_visible(
    database: &Database,
    owner: &str,
    chat_id: i64,
    pinned_only: bool,
    limit: usize,
) -> anyhow::Result<Vec<StoredMemory>> {
    let rows: Vec<MemoryRow> = sqlx::query_as(LIST_VISIBLE)
        .bind(owner)
        .bind(chat_id)
        .bind(i64::from(pinned_only))
        .bind(limit as i64)
        .fetch_all(database.pool())
        .await?;
    rows.into_iter().map(decode).collect()
}

pub(crate) async fn eligible_vector_versions(
    database: &Database,
    owner: &str,
    chat_id: i64,
    folder: Option<&str>,
    provider_space: Option<&str>,
    session_only: bool,
) -> anyhow::Result<Vec<(String, u64)>> {
    let versions: Vec<(String, i64)> = sqlx::query_as(ELIGIBLE_VECTOR_VERSIONS)
        .bind(owner)
        .bind(chat_id)
        .bind(folder.unwrap_or_default())
        .bind(i64::from(session_only))
        .bind(provider_space)
        .fetch_all(database.pool())
        .await?;
    Ok(versions
        .into_iter()
        .map(|(id, version)| (id, version.max(0) as u64))
        .collect())
}

/// Sorted immediate child names of a visible folder, after the optional child name.
pub(crate) async fn visible_subfolders(
    database: &Database,
    owner: &str,
    chat_id: i64,
    folder: &str,
    after: Option<&str>,
    limit: usize,
) -> anyhow::Result<Vec<String>> {
    let prefix = if folder.is_empty() {
        String::new()
    } else {
        format!("{folder}/")
    };
    Ok(sqlx::query_scalar(VISIBLE_SUBFOLDERS)
        .bind(owner)
        .bind(chat_id)
        .bind(prefix)
        .bind(after)
        .bind(limit as i64)
        .fetch_all(database.pool())
        .await?)
}

/// Visible active memories filed directly in one folder, newest first.
pub(crate) async fn list_in_folder(
    database: &Database,
    owner: &str,
    chat_id: i64,
    folder: &str,
    limit: usize,
) -> anyhow::Result<Vec<StoredMemory>> {
    let rows: Vec<MemoryRow> = sqlx::query_as(LIST_IN_FOLDER)
        .bind(owner)
        .bind(chat_id)
        .bind(folder)
        .bind(limit as i64)
        .fetch_all(database.pool())
        .await?;
    rows.into_iter().map(decode).collect()
}

/// Cursor page of visible active memories for the Settings list, ordered by ID.
pub(crate) async fn page_visible_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    owner: &str,
    chat_id: i64,
    query: &str,
    after: Option<&str>,
    limit: usize,
) -> anyhow::Result<Vec<StoredMemory>> {
    let rows: Vec<MemoryRow> = sqlx::query_as(PAGE_VISIBLE)
        .bind(owner)
        .bind(chat_id)
        .bind(query)
        .bind(after)
        .bind(limit as i64)
        .fetch_all(&mut **tx.transaction_mut())
        .await?;
    rows.into_iter().map(decode).collect()
}

/// Embedding job states for the visible memories, for the Settings index status.
/// No chat counts every memory the principal owns.
pub(crate) async fn index_counts_visible_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    owner: &str,
    chat_id: Option<i64>,
) -> anyhow::Result<Vec<(String, i64)>> {
    Ok(sqlx::query_as(INDEX_COUNTS_VISIBLE)
        .bind(owner)
        .bind(chat_id)
        .fetch_all(&mut **tx.transaction_mut())
        .await?)
}

/// The words of a query that are worth matching: runs of letters and digits
/// without filler words and single ASCII letters. A query made only of those
/// matches as the whole text instead.
fn search_terms(query: &str) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    for word in query.split(|c: char| !c.is_alphanumeric()) {
        let lower = word.to_lowercase();
        if word.is_empty()
            || FILLER_WORDS.contains(&lower.as_str())
            || terms.iter().any(|term| term.to_lowercase() == lower)
        {
            continue;
        }
        terms.push(word.to_owned());
    }
    terms.truncate(MAX_SEARCH_TERMS);
    if terms.is_empty() && !query.trim().is_empty() {
        terms.push(query.trim().to_owned());
    }
    terms
}

/// Case-insensitive lexical search over title, folder, applicability and content,
/// restricted to a folder subtree when one is given. A memory matches when it holds
/// any word of the query, so "What is my favourite colour?" finds "Favourite colour
/// is blue". Memories holding more of the words come first, then the newest. A
/// session-only search skips user and project memories before the limit applies.
pub(crate) async fn search_visible(
    database: &Database,
    owner: &str,
    chat_id: i64,
    query: &str,
    folder: Option<&str>,
    limit: usize,
    session_only: bool,
) -> anyhow::Result<Vec<StoredMemory>> {
    let terms = search_terms(query);
    let sql = if terms.is_empty() {
        SEARCH_ALL
    } else {
        SEARCH_BY_WORDS
    };
    let mut search = sqlx::query_as::<_, MemoryRow>(sql)
        .bind(owner)
        .bind(chat_id)
        .bind(folder.unwrap_or_default())
        .bind(limit as i64);
    for slot in 0..MAX_SEARCH_TERMS {
        search = search.bind(terms.get(slot));
    }
    let rows = search
        .bind(session_only as i64)
        .fetch_all(database.pool())
        .await?;
    rows.into_iter().map(decode).collect()
}

pub async fn replay_memory_mutation(
    database: &Database,
    id: &str,
    hash: &str,
) -> anyhow::Result<Option<StoredMemory>> {
    let q = "select request_hash,memory_id,version from memory_mutations where mutation_id=$1";
    let row: Option<(String, String, i64)> = sqlx::query_as(q)
        .bind(id)
        .fetch_optional(database.pool())
        .await?;
    let Some((old, mid, v)) = row else {
        return Ok(None);
    };
    if old != hash {
        anyhow::bail!("Memory mutation id was already used for another request.")
    }
    load_memory(database, &mid, Some(v as u64)).await
}

/// Reset publication eligibility only for visible active versions of the selected
/// local space: one chat's, or every memory the principal owns without a chat.
pub(crate) async fn rebuild_local_index(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal: &str,
    request: &kanto_contracts::memory::ReembedMemory,
) -> anyhow::Result<u64> {
    use super::settings_context_memory as settings;
    settings::authorize(tx, principal, request.chat_id).await?;
    let existing: Option<(String, i64, Option<i64>, i64)> = sqlx::query_as(
        "select principal_id,settings_revision,chat_id,queued from memory_local_rebuilds where operation_id=$1"
    ).bind(&request.operation_id).fetch_optional(&mut **tx.transaction_mut()).await?;
    if let Some((owner, revision, chat, queued)) = existing {
        anyhow::ensure!(
            owner == principal && revision == request.revision && chat == request.chat_id,
            "Rebuild operation identity is already in use."
        );
        return Ok(queued.try_into()?);
    }
    let current = settings::captured_settings(tx).await?;
    let id = kanto_contracts::memory::LOCAL_MINILM_ID;
    if current.revision != request.revision
        || !current.settings.layers.agent
        || current.settings.provider_embedding.is_some()
        || current.settings.embedding_descriptor.as_deref() != Some(id)
    {
        return Err(settings::EmbeddingRevisionConflict.into());
    }
    // Existing jobs can have either the normal record ID or the legacy
    // settings-backfill ID. Reset by identity columns, not only the generated ID.
    let reset = sqlx::query(concat!(
        "update embedding_jobs as j set state='pending',attempts=0,error=null,
            vector_generation=null,updated_at=current_timestamp
         where j.embedding_space=$3 and j.action='upsert' and j.state<>'leased'
           and exists(select 1 from memory_versions m ",
        latest_version!(),
        " where m.id=j.memory_id and m.version=j.memory_version and m.lifecycle='active' and ",
        memory_scope!(),
        ")"
    ))
    .bind(principal)
    .bind(request.chat_id)
    .bind(id)
    .execute(&mut **tx.transaction_mut())
    .await?
    .rows_affected();
    let inserted = sqlx::query(concat!(
        "insert into embedding_jobs(id,memory_id,memory_version,embedding_space,action,state)
           select 'emb_'||m.id||'_'||m.version||'_upsert_'||$3,m.id,m.version,$3,'upsert','pending'
           from memory_versions m ",
        latest_version!(),
        " where m.lifecycle='active' and ",
        memory_scope!(),
        " and not exists(select 1 from embedding_jobs j where j.memory_id=m.id
            and j.memory_version=m.version and j.embedding_space=$3 and j.action='upsert')"
    ))
    .bind(principal)
    .bind(request.chat_id)
    .bind(id)
    .execute(&mut **tx.transaction_mut())
    .await?
    .rows_affected();
    let queued = reset
        .checked_add(inserted)
        .ok_or_else(|| anyhow::anyhow!("Rebuild count overflow."))?;
    sqlx::query("insert into memory_local_rebuilds(operation_id,principal_id,settings_revision,chat_id,queued)
        values($1,$2,$3,$4,$5)")
        .bind(&request.operation_id).bind(principal).bind(request.revision)
        .bind(request.chat_id).bind(i64::try_from(queued)?)
        .execute(&mut **tx.transaction_mut()).await?;
    Ok(queued)
}

pub async fn pending_embedding_jobs(
    database: &Database,
    action: &str,
    limit: usize,
) -> anyhow::Result<Vec<EmbeddingJobRow>> {
    let q = "select j.id,j.memory_id,j.memory_version,j.embedding_space,j.action,m.folder,m.applies_when,m.title,m.content from embedding_jobs j join memory_versions m on m.id=j.memory_id and m.version=j.memory_version where not exists(select 1 from memory_embedding_spaces s where s.id=j.embedding_space) and j.state in ('pending','failed') and j.attempts<3 and j.action=$2 and (j.action='delete' or (m.lifecycle='active' and not exists(select 1 from memory_versions later where later.id=m.id and later.version>m.version) and j.embedding_space=(select embedding_descriptor from memory_settings where id=1 and agent_enabled=1))) order by j.created_at,j.id limit $1";
    Ok(sqlx::query_as(q)
        .bind(limit as i64)
        .bind(action)
        .fetch_all(database.pool())
        .await?)
}

pub async fn lease_embedding_job(database: &Database, id: &str) -> anyhow::Result<bool> {
    let now = unix_timestamp()?.to_string();
    let q = "update embedding_jobs set state='leased',attempts=attempts+1,error=null,updated_at=$2 where id=$1 and state in ('pending','failed') and attempts<3 and (action='delete' or (embedding_space=(select embedding_descriptor from memory_settings where id=1 and agent_enabled=1) and exists(select 1 from memory_versions m where m.id=embedding_jobs.memory_id and m.version=embedding_jobs.memory_version and m.lifecycle='active' and not exists(select 1 from memory_versions later where later.id=m.id and later.version>m.version))))";
    let changed = sqlx::query(q)
        .bind(id)
        .bind(&now)
        .execute(database.pool())
        .await?
        .rows_affected();
    Ok(changed == 1)
}

pub(crate) async fn local_embedding_current(database: &Database, id: &str) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from embedding_jobs j join memory_versions m on m.id=j.memory_id and m.version=j.memory_version join memory_settings s on s.id=1 and s.agent_enabled=1 and s.embedding_descriptor=j.embedding_space where j.id=$1 and j.state='leased' and j.action='upsert' and m.lifecycle='active' and not exists(select 1 from memory_versions later where later.id=m.id and later.version>m.version))")
        .bind(id).fetch_one(database.pool()).await?)
}

/// Startup only, under the installation lease: jobs leased by a stopped runtime
/// return to pending, or to failed once they have used every attempt, so a job
/// that keeps crashing the runtime still stops at the claim limit.
pub async fn requeue_leased_embedding_jobs(database: &Database) -> anyhow::Result<u64> {
    let now = unix_timestamp()?.to_string();
    let q = "update embedding_jobs set state=case when attempts<3 then 'pending' else 'failed' end,error=case when attempts<3 then error else 'Interrupted by a runtime restart after the last attempt.' end,updated_at=$1 where state='leased' and not exists(select 1 from memory_embedding_spaces s where s.id=embedding_jobs.embedding_space)";
    let changed = sqlx::query(q)
        .bind(&now)
        .execute(database.pool())
        .await?
        .rows_affected();
    Ok(changed)
}

pub async fn finish_embedding_job(
    database: &Database,
    id: &str,
    generation: Option<&str>,
    error: Option<&str>,
) -> anyhow::Result<()> {
    let now = unix_timestamp()?.to_string();
    let mut tx = database.write_transaction().await?;
    if generation.is_none() && error.is_none() {
        // No vector was published. Only an active version can become eligible again.
        let active = "update embedding_jobs set state='pending',attempts=max(0,attempts-1),updated_at=$2 where id=$1 and state='leased' and action='upsert' and exists(select 1 from memory_versions m where m.id=embedding_jobs.memory_id and m.version=embedding_jobs.memory_version and m.lifecycle='active' and not exists(select 1 from memory_versions later where later.id=m.id and later.version>m.version))";
        sqlx::query(active)
            .bind(id)
            .bind(&now)
            .execute(&mut **tx.transaction_mut())
            .await?;
        sqlx::query(
            "delete from embedding_jobs where id=$1 and state='leased' and action='upsert'",
        )
        .bind(id)
        .execute(&mut **tx.transaction_mut())
        .await?;
    } else {
        let state = if error.is_some() {
            "failed"
        } else {
            "committed"
        };
        sqlx::query("update embedding_jobs set state=$2,vector_generation=$3,error=$4,updated_at=$5 where id=$1 and state='leased'")
            .bind(id)
            .bind(state)
            .bind(generation)
            .bind(error)
            .bind(&now)
            .execute(&mut **tx.transaction_mut())
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

fn decode(row: MemoryRow) -> anyhow::Result<StoredMemory> {
    let scope = parse_memory_scope(&row.scope_kind)?;
    Ok(StoredMemory {
        id: row.id,
        version: row.version.max(0) as u64,
        scope,
        scope_id: row.scope_id,
        owner_id: row.owner_id,
        title: row.title,
        folder: row.folder,
        kind: parse_memory_kind(&row.kind)?,
        when: row.applies_when,
        content: row.content,
        pinned: row.pinned,
        lifecycle: parse_memory_lifecycle(&row.lifecycle)?,
        provenance: serde_json::from_str(&row.provenance_json)?,
        sources: serde_json::from_str(&row.sources_json)?,
        desired_embedding_space: row.desired_embedding_space,
        updated_at: row.updated_at,
    })
}

pub(super) async fn persist_common_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    m: &StoredMemory,
    mutation: &str,
    hash: &str,
) -> anyhow::Result<()> {
    // A version copied from an older one can carry no space, for example one written
    // before embeddings were turned on. Index it in the selection current at write time.
    let space: Option<String> = match &m.desired_embedding_space {
        Some(space) => Some(space.clone()),
        None => sqlx::query_scalar::<_, Option<String>>(
            "select embedding_descriptor from memory_settings where id=1 and agent_enabled=1",
        )
        .fetch_optional(&mut **tx)
        .await?
        .flatten(),
    };
    let q = "insert into memory_versions(id,version,scope_kind,scope_id,owner_id,title,folder,kind,applies_when,content,pinned,lifecycle,provenance_json,sources_json,desired_embedding_space,bot_scope)values($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16)";
    sqlx::query(q)
        .bind(&m.id)
        .bind(m.version as i64)
        .bind(if m.scope == MemoryScope::Bot {
            "user"
        } else {
            m.scope.as_str()
        })
        .bind(m.scope_id)
        .bind(&m.owner_id)
        .bind(&m.title)
        .bind(&m.folder)
        .bind(m.kind.as_str())
        .bind(&m.when)
        .bind(&m.content)
        .bind(m.pinned)
        .bind(m.lifecycle.as_str())
        .bind(serde_json::to_string(&m.provenance)?)
        .bind(serde_json::to_string(&m.sources)?)
        .bind(&space)
        .bind(m.scope == MemoryScope::Bot)
        .execute(&mut **tx)
        .await?;
    sqlx::query("insert into memory_mutations(mutation_id,request_hash,memory_id,version)values($1,$2,$3,$4)").bind(mutation).bind(hash).bind(&m.id).bind(m.version as i64).execute(&mut **tx).await?;
    let action = if m.lifecycle == MemoryLifecycle::Active {
        "upsert"
    } else {
        "delete"
    };
    // A deleted memory may hold vectors in every space it was ever indexed in, so
    // each of those spaces gets a delete job. Spaces come from the jobs that indexed
    // it too, since a reindex records its space there. A live version has one target,
    // the space resolved above from the selection current at write time.
    let spaces: Vec<String> = if action == "delete" {
        sqlx::query_scalar("select embedding_space from embedding_jobs where memory_id=$1 union select desired_embedding_space from memory_versions where id=$1 and desired_embedding_space is not null")
            .bind(&m.id)
            .fetch_all(&mut **tx)
            .await?
    } else {
        space.iter().cloned().collect()
    };
    for space in spaces {
        sqlx::query("insert or ignore into embedding_jobs(id,memory_id,memory_version,embedding_space,action,state)values($1,$2,$3,$4,$5,'pending')").bind(format!("emb_{}_{}_{}_{}", m.id, m.version, action, space)).bind(&m.id).bind(m.version as i64).bind(&space).bind(action).execute(&mut **tx).await?;
    }
    Ok(())
}
