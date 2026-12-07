//! Current chat-budget scope predicates, read inside the acceptance writer.
use crate::storage::db::Transaction;

pub(crate) async fn current_scope_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    chat: i64,
    bot: Option<&str>,
    project: Option<&str>,
) -> anyhow::Result<bool> {
    Ok( sqlx::query_scalar("select exists(select 1 from users u join chats c on c.id=$2 where u.id=$1 and u.enabled=true and u.role='admin' and not exists(select 1 from project_owners p where p.project_id=c.project_id and p.principal_id<>$1) and not exists(select 1 from task_executions t join agent_runs r on coalesce(r.root_run_id,r.id)=t.run_id where r.chat_id=c.id and t.principal_id<>$1) and (($3 is null and not exists(select 1 from chat_bots cb where cb.chat_id=c.id)) or exists(select 1 from chat_bots cb join bots b on b.id=cb.bot_id where cb.chat_id=c.id and cb.bot_id=$3 and b.principal_id=$1)) and ($4 is null or exists(select 1 from workspaces w where w.id=$4 and w.principal_id=$1)))")
        .bind(principal).bind(chat).bind(bot).bind(project)
        .fetch_one(&mut **tx.transaction_mut()).await?)
}
