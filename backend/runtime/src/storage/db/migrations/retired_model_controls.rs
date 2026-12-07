//! Remove retired controls without touching credentials, models or run history.
use crate::storage::db::Database;

pub(super) async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    sqlx::raw_sql(
        "drop trigger if exists model_settings_chat_deleted;
         drop table if exists model_settings;
         drop table if exists provider_model_defaults;
         update provider_pools
         set payload=json_remove(payload,'$.queue_deadline_seconds')
         where json_valid(payload) and json_type(payload,'$.queue_deadline_seconds') is not null;
         update agent_runs
         set request_json=json_remove(request_json,'$.model_settings','$.model_settings_revision','$.selected_pool.pool.configuration.queue_deadline_seconds')
         where json_valid(request_json)
           and (json_type(request_json,'$.model_settings') is not null
             or json_type(request_json,'$.model_settings_revision') is not null
             or json_type(request_json,'$.selected_pool.pool.configuration.queue_deadline_seconds') is not null);"
    ).execute(&mut **tx.transaction_mut()).await?;
    tx.commit().await?;
    Ok(())
}
