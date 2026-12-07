//! `chat_context_usage` accumulation and read.
use crate::storage::db::Database;
use crate::storage::unix_timestamp;
use kanto_contracts::conversations::sessions::ChatContextUsage;

#[derive(sqlx::FromRow)]
struct ContextRow {
    chat_id: i64,
    provider_id: String,
    model_id: String,
    input_tokens: i64,
    output_tokens: i64,
    context_window: Option<i64>,
    input_cost: Option<f64>,
    output_cost: Option<f64>,
    cache_read_cost: Option<f64>,
    cache_write_cost: Option<f64>,
}

impl From<ContextRow> for ChatContextUsage {
    fn from(row: ContextRow) -> Self {
        Self {
            chat_id: row.chat_id,
            provider_id: row.provider_id,
            model_id: row.model_id,
            input_tokens: row.input_tokens.max(0) as u64,
            output_tokens: row.output_tokens.max(0) as u64,
            context_window: row.context_window.map(|v| v.max(0) as u64),
            input_cost: row.input_cost.filter(valid_cost),
            output_cost: row.output_cost.filter(valid_cost),
            cache_read_cost: row.cache_read_cost.filter(valid_cost),
            cache_write_cost: row.cache_write_cost.filter(valid_cost),
        }
    }
}

pub async fn load_chat_context_usage(
    database: &Database,
    chat_id: i64,
) -> anyhow::Result<Option<ChatContextUsage>> {
    let query = "select chat_id,provider_id,model_id,input_tokens,output_tokens,context_window,input_cost,output_cost,cache_read_cost,cache_write_cost from chat_context_usage where chat_id=$1";
    let row: Option<ContextRow> = sqlx::query_as(query)
        .bind(chat_id)
        .fetch_optional(database.pool())
        .await?;
    Ok(row.map(Into::into))
}

fn valid_cost(cost: &f64) -> bool {
    cost.is_finite() && *cost >= 0.0
}

#[allow(clippy::too_many_arguments)]
pub async fn persist_context_usage(
    database: &Database,
    run_id: &str,
    provider_id: &str,
    model_id: &str,
    input_tokens: i64,
    output_tokens: i64,
    context_window: Option<i64>,
    input_cost: Option<f64>,
    output_cost: Option<f64>,
    cache_read_cost: Option<f64>,
    cache_write_cost: Option<f64>,
) -> anyhow::Result<ChatContextUsage> {
    let now = unix_timestamp()?.to_string();
    let query = "insert into chat_context_usage(chat_id,provider_id,model_id,input_tokens,output_tokens,context_window,input_cost,output_cost,cache_read_cost,cache_write_cost,updated_at) select chat_id,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11 from agent_runs where id=$1 on conflict(chat_id) do update set provider_id=excluded.provider_id,model_id=excluded.model_id,input_tokens=excluded.input_tokens,output_tokens=excluded.output_tokens,context_window=excluded.context_window,input_cost=case when chat_context_usage.input_cost between 0.0 and 1.7976931348623157e308 and chat_context_usage.input_cost+excluded.input_cost between 0.0 and 1.7976931348623157e308 then chat_context_usage.input_cost+excluded.input_cost end,output_cost=case when chat_context_usage.output_cost between 0.0 and 1.7976931348623157e308 and chat_context_usage.output_cost+excluded.output_cost between 0.0 and 1.7976931348623157e308 then chat_context_usage.output_cost+excluded.output_cost end,cache_read_cost=case when chat_context_usage.cache_read_cost between 0.0 and 1.7976931348623157e308 and chat_context_usage.cache_read_cost+excluded.cache_read_cost between 0.0 and 1.7976931348623157e308 then chat_context_usage.cache_read_cost+excluded.cache_read_cost end,cache_write_cost=case when chat_context_usage.cache_write_cost between 0.0 and 1.7976931348623157e308 and chat_context_usage.cache_write_cost+excluded.cache_write_cost between 0.0 and 1.7976931348623157e308 then chat_context_usage.cache_write_cost+excluded.cache_write_cost end,updated_at=excluded.updated_at returning chat_id,provider_id,model_id,input_tokens,output_tokens,context_window,input_cost,output_cost,cache_read_cost,cache_write_cost";
    let row: ContextRow = sqlx::query_as(query)
        .bind(run_id)
        .bind(provider_id)
        .bind(model_id)
        .bind(input_tokens)
        .bind(output_tokens)
        .bind(context_window)
        .bind(input_cost.filter(valid_cost))
        .bind(output_cost.filter(valid_cost))
        .bind(cache_read_cost.filter(valid_cost))
        .bind(cache_write_cost.filter(valid_cost))
        .bind(&now)
        .fetch_optional(database.pool())
        .await?
        .ok_or_else(|| anyhow::anyhow!("agent run does not exist"))?;
    Ok(row.into())
}
