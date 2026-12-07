//! Credential-storage driver facts. The credential policy owner (protection,
//! store split, legacy references) stays in `credentials`; this module only
//! reports where the SQLite file actually lives so provider credentials keep
//! their database-adjacent custody instead of silently moving to another root.

pub(crate) mod named;
pub mod values;

use crate::storage::db::Database;
use std::path::PathBuf;

/// The on-disk SQLite database path, when the runtime uses one. An in-memory
/// database has no file.
pub async fn sqlite_database_file(database: &Database) -> anyhow::Result<Option<PathBuf>> {
    {
        let pool = database.pool();
        let rows = sqlx::query("pragma database_list").fetch_all(pool).await?;
        Ok(rows
            .iter()
            .find_map(|row| sqlx::Row::try_get::<String, _>(row, "file").ok())
            .filter(|path| !path.is_empty())
            .map(PathBuf::from))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sqlite_file_path_is_reported_and_memory_is_not() {
        let memory = Database::connect("sqlite::memory:").await.unwrap();
        assert_eq!(sqlite_database_file(&memory).await.unwrap(), None);

        let path = std::env::temp_dir().join(format!(
            "kanto-credential-query-{}-{}.sqlite3",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let url = format!("sqlite://{}", path.display());
        let file = Database::connect(&url).await.unwrap();
        assert_eq!(
            sqlite_database_file(&file).await.unwrap().as_deref(),
            Some(path.as_path())
        );
        if let Some(pool) = file.sqlite_pool() {
            pool.close().await;
        }
        if let Some(pool) = memory.sqlite_pool() {
            pool.close().await;
        }
        let _ = std::fs::remove_file(&path);
    }
}
