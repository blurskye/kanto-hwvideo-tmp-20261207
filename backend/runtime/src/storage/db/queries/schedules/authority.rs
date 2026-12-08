//! Caller supplies the SAME task acceptance writer. No process/provider waits.
use crate::storage::db::{Database, Transaction};
#[cfg(test)]
mod tests;
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Epochs {
    pub owner: i64,
    pub bot: Option<i64>,
}
pub(crate) async fn epochs(
    tx: &mut Transaction<'_>,
    owner: &str,
    bot: Option<&str>,
) -> anyhow::Result<Option<Epochs>> {
    let row: Option<(i64,Option<i64>)> = sqlx::query_as("select eu.epoch,eb.epoch from users u join connector_authority_epochs eu on eu.kind='owner' and eu.id=u.id left join bots b on b.id=$2 and b.principal_id=u.id left join connector_authority_epochs eb on eb.kind='bot' and eb.id=b.id where u.id=$1 and u.enabled=1 and u.role='admin' and ($2 is null or (b.id is not null and eb.epoch is not null))")
        .bind(owner).bind(bot).fetch_optional(&mut **tx.transaction_mut()).await?;
    Ok(row.map(|r| Epochs {
        owner: r.0,
        bot: r.1,
    }))
}
pub(crate) async fn freeze(
    tx: &mut Transaction<'_>,
    occurrence: &str,
    run: &str,
    owner: &str,
    bot: Option<&str>,
    expected: &Epochs,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        epochs(tx, owner, bot).await?.as_ref() == Some(expected),
        "Schedule owner/bot authority changed during common task preparation."
    );
    sqlx::query("insert into schedule_effect_authority_captures(occurrence_id,run_id,principal_id,owner_epoch,bot_id,bot_epoch) values($1,$2,$3,$4,$5,$6)")
        .bind(occurrence).bind(run).bind(owner).bind(expected.owner).bind(bot).bind(expected.bot).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}
pub(crate) async fn matches_capture_in(
    tx: &mut Transaction<'_>,
    occurrence: &str,
    run: &str,
    principal: &str,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from schedule_effect_authority_captures where occurrence_id=$1 and run_id=$2 and principal_id=$3)")
        .bind(occurrence).bind(run).bind(principal).fetch_one(&mut **tx.transaction_mut()).await?)
}

pub(crate) async fn is_scheduled_root(database: &Database, run: &str) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from schedule_effect_authority_captures where run_id=$1)",
    )
    .bind(run)
    .fetch_one(database.pool())
    .await?)
}

/// None is ordinary work. A scheduled run/child without an atomic capture is
/// NOT ordinary: false denies historical/uninstalled destructive authority.
pub(crate) async fn current(database: &Database, run: &str) -> anyhow::Result<Option<bool>> {
    let mut tx = database.transaction().await?;
    let current = current_in(&mut tx, run).await?;
    tx.commit().await?;
    Ok(current)
}

pub(super) async fn current_in(
    tx: &mut Transaction<'_>,
    run: &str,
) -> anyhow::Result<Option<bool>> {
    let original_run =
        crate::storage::db::queries::runs::root_reports::original_run_in(tx, run).await?;
    let row: Option<(String,i64,Option<String>,Option<i64>)> = sqlx::query_as("select principal_id,owner_epoch,bot_id,bot_epoch from schedule_effect_authority_captures where run_id=$1")
        .bind(&original_run).fetch_optional(&mut **tx.transaction_mut()).await?;
    if let Some((owner, epoch, bot, bot_epoch)) = row {
        let current = epochs(tx, &owner, bot.as_deref()).await?;
        return Ok(Some(
            current
                == Some(Epochs {
                    owner: epoch,
                    bot: bot_epoch,
                }),
        ));
    }
    let scheduled: bool = sqlx::query_scalar(
        "select exists(select 1 from prompt_schedule_occurrences where run_id=$1)",
    )
    .bind(&original_run)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    Ok(scheduled.then_some(false))
}
