//! Owns SQLite connections, transactions, migrations, domain queries and storage maintenance.
//! `db::Database`, `installed::DurableStore`, `maintenance::Maintenance` and
//! `unix_timestamp` are the main entry points.
//! Domain modules decide access and which changes must commit together; the
//! daemon owns opening installed resources and their lifetime.

pub mod db;
pub mod installed;
pub mod maintenance;

/// Seconds since the Unix epoch, the timestamp form persisted by every table.
pub fn unix_timestamp() -> anyhow::Result<u64> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs())
}
