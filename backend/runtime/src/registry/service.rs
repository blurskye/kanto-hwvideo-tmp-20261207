//! Sidebar registry policy: table validation and title cleaning.
use crate::storage::db::Database;

pub(crate) async fn create_task_note(
    database: &Database,
    lifecycle: &crate::resources::RuntimeLifecycle,
    request: &crate::runs::context::AdmittedRunRequest,
    run: &str,
    title: &str,
    location: Option<&str>,
) -> anyhow::Result<(i64, String)> {
    let title = clean_item_title("tasks", title)?;
    let location = location.map(str::trim).filter(|value| !value.is_empty());
    let mut tx = database.write_transaction().await?;
    crate::tools::dispatch::require_app_write(&mut tx, lifecycle, request, run).await?;
    let id = crate::storage::db::queries::registry::create_sidebar_item_in(
        &mut tx, "tasks", &title, location,
    )
    .await?;
    tx.commit().await?;
    Ok((id, title))
}

fn clean_item_title(table: &str, title: &str) -> anyhow::Result<String> {
    let fallback = match table {
        "projects" => "Untitled project",
        "tasks" => "Untitled task",
        "workflows" => "Untitled workflow",
        _ => anyhow::bail!("invalid sidebar table"),
    };
    Ok(crate::projects::service::clean_title(title, fallback))
}
