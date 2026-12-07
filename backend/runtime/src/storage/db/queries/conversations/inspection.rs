//! Inspection reads: the baseline anchor, the last metrics record and the
//! bounded injection page. Display policy and capture decisions stay with
//! `crate::conversations::inspection`.

use crate::storage::db::Database;
use kanto_contracts::inspection::RequestMetrics;

pub type InjectionRow = (
    i64,
    String,
    String,
    String,
    i64,
    Option<i64>,
    Option<String>,
    Option<String>,
);

/// First known main baseline row for the chat, if captured.
pub async fn baseline_id(database: &Database, chat_id: i64) -> anyhow::Result<Option<i64>> {
    // A baseline is prompt-wide, not an append at its later capture timestamp.
    // Select only the known main-baseline labels, never a subagent's system row.
    let sql = "select min(id) from messages where chat_id=$1 and role='runtime_injection' and ((tool_title='System prompt' and tool_target='system') or (tool_title='Capture unavailable · System prompt' and tool_target='not captured'))";
    Ok({
        let pool = database.pool();
        sqlx::query_scalar(sql)
            .bind(chat_id)
            .fetch_one(pool)
            .await?
    })
}

/// The latest bounded request-metrics payload for the chat.
pub async fn latest_metrics(
    database: &Database,
    chat_id: i64,
) -> anyhow::Result<Option<RequestMetrics>> {
    let sql = "select id, content from messages where chat_id=$1 and role='runtime_metrics'
        and length(content)<=4096 and instr(content,char(0))=0 order by id desc limit 1";
    let Some((id, content)) = sqlx::query_as::<_, (i64, String)>(sql)
        .bind(chat_id)
        .fetch_optional(database.pool())
        .await?
    else {
        return Ok(None);
    };
    if let Ok(metrics) = serde_json::from_str(&content) {
        return Ok(Some(metrics));
    }
    tracing::warn!(
        chat_id,
        message_id = id,
        "Stored request metrics are unreadable"
    );
    Ok(None)
}

/// Bounded display data plus one safe correlation ID, never native replay.
/// Message IDs preserve capture chronology; the join is within this chat.
pub async fn injection_rows(
    database: &Database,
    request: &InjectionQuery,
) -> anyhow::Result<Vec<InjectionRow>> {
    // Reasoning is independent of the bounded preview and private replay.
    // JSON quoting preserves embedded NULs through SQLite's text paging too.
    let sql = concat!(
        "with captures as (",
        "select i.*,case when c.content!='' then '{\"thinking\": '||json_quote(c.content)||'}'||char(10,10)||i.content else i.content end as display ",
        "from messages i left join messages c on c.chat_id=i.chat_id and c.role='runtime_compaction' ",
        "and c.id=case when json_valid(i.tool_presentation_json) then json_extract(i.tool_presentation_json,'$.compaction_id') end ",
        "and i.tool_title in ('Compaction · Harness','Compaction · Native') ",
        "where i.chat_id=$1 and i.role='runtime_injection' and i.id<$2 and (cast($3 as bigint) is null or i.id=$3)) ",
        "select i.id,coalesce(i.tool_title,'Injected context'),coalesce(i.tool_target,'user'),case when length(cast(i.display as blob)) <= 16777216 then i.display else 'Capture exceeds the inspection limit.' end,cast(length(i.display) as bigint),a.id,",
        "case when json_valid(a.provider_payload_json) then case when a.role='tool' then json_extract(a.provider_payload_json,'$.tool_call_id') when a.role='assistant' and json_array_length(a.provider_payload_json,'$.tool_calls')=1 then json_extract(a.provider_payload_json,'$.tool_calls[0].id') end end",
        ",substr(i.tool_presentation_json,1,256) from captures i left join messages a on a.id=(select max(p.id) from messages p where p.chat_id=i.chat_id and p.id<i.id and p.role in ('user','assistant','thinking','tool')) order by i.id desc limit 11",
    );
    Ok(sqlx::query_as::<_, InjectionRow>(sql)
        .bind(request.chat_id)
        .bind(request.before)
        .bind(request.message_id)
        .fetch_all(database.pool())
        .await?)
}

/// Bind values for one capture page; a missing message ID lists captures.
pub struct InjectionQuery {
    pub chat_id: i64,
    pub before: i64,
    pub message_id: Option<i64>,
}
