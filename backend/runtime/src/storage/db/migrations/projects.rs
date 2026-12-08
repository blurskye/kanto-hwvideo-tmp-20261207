//! Visibility flags leave all owned project and directory references in place.
use super::bookkeeping::add_column;
use crate::storage::db::Database;

pub(crate) async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    for (table, statement) in [
        ("projects", "alter table projects add column forgotten integer not null default 0 check(forgotten in (0,1))"),
        ("workspaces", "alter table workspaces add column forgotten integer not null default 0 check(forgotten in (0,1))"),
    ] {
        add_column(&mut tx, table, "forgotten", statement).await?;
    }
    add_column(
        &mut tx,
        "projects",
        "made_by",
        "alter table projects add column made_by text",
    )
    .await?;
    tx.commit().await
}
