//! Database connection, migration and domain-named query owners.
//! Domain services retain authorization and atomic orchestration.
//!
//! Production SQLx, driver handles, binding and row decoding stay below this
//! module. `Database` and `Transaction` are opaque so domains share one atomic
//! boundary through named query functions instead of matching on pools.

/// External production builds cannot name the domain query modules and cannot
/// open a raw driver connection. Collected only while rustdoc runs without the
/// fixture feature, so `cargo test -p kanto-runtime --doc` exercises the
/// production public surface instead of source-string scans.
///
/// ```compile_fail
/// use kanto_runtime::storage::db::queries;
/// ```
///
/// ```compile_fail
/// let _ = kanto_runtime::storage::db::Database::connect("sqlite::memory:");
/// ```
#[cfg(all(doctest, not(any(test, feature = "test-support"))))]
#[doc(hidden)]
pub struct QueryModulePrivacy;

mod connection;
pub(crate) mod git_operations;
mod lease;
pub mod migrations;
/// Domain-named query modules. Crate-private in production; the
/// `test-support` feature widens visibility only for disposable downstream
/// fixtures, which production builds never enable.
#[cfg(any(test, feature = "test-support"))]
pub mod queries;
#[cfg(not(any(test, feature = "test-support")))]
pub(crate) mod queries;
pub mod signals;
#[cfg(test)]
pub(crate) mod test_support;
mod transactions;

pub use connection::Database;
pub(crate) use lease::{
    canonical_sqlite_file_from_url, reject_external_storage_url, resolve_physical_file, FileLease,
    StoreLease,
};
pub(in crate::storage::db) use transactions::with_transaction;
pub use transactions::Transaction;

/// Whether a cause in an error chain is a storage driver fault. Code outside
/// storage asks this instead of naming the driver's error type.
pub fn is_driver_fault(cause: &(dyn std::error::Error + 'static)) -> bool {
    cause.is::<sqlx::Error>()
}

/// Whether a write can be retried after SQLite lock contention.
pub(crate) fn is_retryable_write(error: &anyhow::Error) -> bool {
    match error.downcast_ref::<sqlx::Error>() {
        Some(sqlx::Error::PoolTimedOut) => true,
        Some(sqlx::Error::Database(error)) => error
            .code()
            .and_then(|code| code.parse::<u32>().ok())
            // Extended SQLite codes carry the primary code in the low byte.
            .is_some_and(|code| matches!(code & 0xff, 5 | 6)), // BUSY or LOCKED
        _ => false,
    }
}

#[cfg(test)]
mod boundary_tests {
    /// Production SQLx, raw pool matching and inner transactions stay inside
    /// this corner. Test fixtures may use raw handles under `cfg(test)`.
    #[test]
    fn production_sources_keep_sqlx_inside_storage_db() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut offenders = Vec::new();
        walk(&root, &mut offenders);
        assert!(
            offenders.is_empty(),
            "production SQLx or pool matching escaped storage/db: {offenders:?}"
        );
    }

    /// The SQLite-only release keeps no PostgreSQL driver, pool or row type in
    /// production sources. The unsupported-storage guard names PostgreSQL in
    /// strings and comments; driver APIs and typed pools must be gone.
    #[test]
    fn production_sources_keep_no_postgres_driver() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut offenders = Vec::new();
        scan_for_postgres_driver(&root, &mut offenders);
        assert!(
            offenders.is_empty(),
            "PostgreSQL driver types leaked into the SQLite-only build: {offenders:?}"
        );
    }

    const POSTGRES_DRIVER_MARKERS: &[&str] = &[
        "sqlx::postgres",
        "sqlx::Pg",
        "PgPool",
        "PgConnection",
        "PgConnectOptions",
        "PgPoolOptions",
        "PgRow",
    ];

    fn scan_for_postgres_driver(dir: &std::path::Path, offenders: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                scan_for_postgres_driver(&path, offenders);
                continue;
            }
            if path.extension().is_none_or(|extension| extension != "rs") {
                continue;
            }
            let relative = path
                .strip_prefix(env!("CARGO_MANIFEST_DIR"))
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let filename = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            if relative.contains("/tests/")
                || relative.contains("_tests/")
                || filename == "tests.rs"
                || filename.ends_with("_tests.rs")
            {
                continue;
            }
            let Ok(source) = std::fs::read_to_string(&path) else {
                continue;
            };
            let production = strip_cfg_test_modules(&source);
            for (index, line) in production.lines().enumerate() {
                let text = line.trim_start();
                if text.starts_with("//") {
                    continue;
                }
                if POSTGRES_DRIVER_MARKERS
                    .iter()
                    .any(|marker| line.contains(marker))
                {
                    offenders.push(format!("{relative}:{}", index + 1));
                }
            }
        }
    }

    fn walk(dir: &std::path::Path, offenders: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, offenders);
                continue;
            }
            if path.extension().is_none_or(|extension| extension != "rs") {
                continue;
            }
            let relative = path
                .strip_prefix(env!("CARGO_MANIFEST_DIR"))
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if relative.starts_with("src/storage/db/") {
                continue;
            }
            // Dedicated test files are fixtures, not production sources.
            let filename = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            if relative.contains("/tests/")
                || relative.contains("_tests/")
                || filename == "tests.rs"
                || filename.ends_with("_tests.rs")
            {
                continue;
            }
            let Ok(source) = std::fs::read_to_string(&path) else {
                continue;
            };
            let production = strip_cfg_test_modules(&source);
            for (index, line) in production.lines().enumerate() {
                let text = line.trim_start();
                if text.starts_with("//") {
                    continue;
                }
                if line.contains("sqlx::")
                    || line.contains("Database::Sqlite")
                    || line.contains("Database::Postgres")
                {
                    offenders.push(format!("{relative}:{}", index + 1));
                }
            }
        }
    }

    /// Remove `#[cfg(test)]` items so fixture-only driver access does not count
    /// as a production escape.
    fn strip_cfg_test_modules(source: &str) -> String {
        let mut output = String::with_capacity(source.len());
        let mut depth = 0i32;
        let mut skipping_at: Option<i32> = None;
        for line in source.lines() {
            if skipping_at.is_none() && is_test_cfg(line) {
                skipping_at = Some(depth);
                continue;
            }
            if let Some(start) = skipping_at {
                depth += delta(line);
                if depth <= start {
                    skipping_at = None;
                }
                continue;
            }
            output.push_str(line);
            output.push('\n');
            depth += delta(line);
        }
        output
    }

    /// Whether an attribute whole-line gates an item on a test build. Only
    /// `#[cfg(test)]` and `#[cfg(all(test, ...))]` whose first direct argument
    /// is exactly `test` are provably test-only. `not(test)`, `any(test, ...)`
    /// and `feature = "test"`/`"test-support"` stay production-reachable, so
    /// driver access behind them must still be flagged by the boundary scan.
    fn is_test_cfg(line: &str) -> bool {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("#[cfg(") else {
            return false;
        };
        let Some(inner) = rest.strip_suffix(")]") else {
            return false;
        };
        let inner = inner.trim();
        if inner == "test" {
            return true;
        }
        let Some(args) = inner
            .strip_prefix("all(")
            .and_then(|args| args.strip_suffix(')'))
        else {
            return false;
        };
        args.split(',')
            .next()
            .is_some_and(|first| first.trim() == "test")
    }

    #[test]
    fn only_provably_test_cfg_items_are_stripped() {
        // Positive: exact `test` or `all(test, ...)` with `test` first.
        for source in [
            "#[cfg(test)]\nmod fixture {\n    use sqlx::SqlitePool;\n}\n",
            "#[cfg(all(test, unix))]\nmod fixture {\n    use sqlx::SqlitePool;\n}\n",
            "#[cfg(all(test, feature = \"server\"))]\nmod fixture {\n    let _ = sqlx::query;\n}\n",
        ] {
            let stripped = strip_cfg_test_modules(source);
            assert!(
                !stripped.contains("sqlx::"),
                "provably test-only fixture must be stripped: {source:?} -> {stripped:?}"
            );
        }
        // Negative: production-reachable cfg forms must stay in the scan.
        for source in [
            "#[cfg(not(test))]\nmod production {\n    let _ = sqlx::query;\n}\n",
            "#[cfg(any(test, unix))]\nmod production {\n    let _ = sqlx::query;\n}\n",
            "#[cfg(feature = \"test\")]\nmod production {\n    let _ = sqlx::query;\n}\n",
            "#[cfg(all(unix, feature = \"test-support\"))]\nmod production {\n    let _ = sqlx::query;\n}\n",
            "#[cfg(all(unix, test))]\nmod production {\n    let _ = sqlx::query;\n}\n",
        ] {
            let stripped = strip_cfg_test_modules(source);
            assert!(
                stripped.contains("sqlx::"),
                "production-reachable driver access must remain flagged: {source:?} -> {stripped:?}"
            );
        }
        assert!(is_test_cfg("#[cfg(test)]"));
        assert!(is_test_cfg("    #[cfg(all(test, unix))]"));
        assert!(!is_test_cfg("#[cfg(not(test))]"));
        assert!(!is_test_cfg("#[cfg(any(test, unix))]"));
        assert!(!is_test_cfg("#[cfg(feature = \"test\")]"));
        assert!(!is_test_cfg(
            "#[cfg(all(unix, feature = \"test-support\"))]"
        ));
    }

    fn delta(line: &str) -> i32 {
        i32::try_from(line.matches('{').count()).unwrap_or(0)
            - i32::try_from(line.matches('}').count()).unwrap_or(0)
    }
}
