//! Read-only bounded on-disk measurements. Missing/partial is explicit.
use kanto_contracts::data_maintenance::ByteMeasurement;
use std::{
    fs,
    path::{Path, PathBuf},
};
const MAX_ENTRIES: usize = 20_000;
fn file(path: &Path, at: i64, absence_is_zero: bool) -> ByteMeasurement {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => ByteMeasurement {
            bytes: Some(meta.len()),
            observed_at: at,
            complete: true,
            explanation: "On-disk bytes observed; allocated blocks may differ.".into(),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && absence_is_zero => ByteMeasurement {
            bytes: Some(0),
            observed_at: at,
            complete: true,
            explanation: "No sidecar existed at observation time.".into(),
        },
        _ => unavailable(at, "The owner file could not be measured safely."),
    }
}
fn unavailable(at: i64, reason: &str) -> ByteMeasurement {
    ByteMeasurement {
        bytes: None,
        observed_at: at,
        complete: false,
        explanation: reason.into(),
    }
}
fn directory(path: &Path, at: i64) -> ByteMeasurement {
    let Ok(root) = fs::symlink_metadata(path) else {
        return unavailable(
            at,
            "The local-file root could not be read; it was not created or reset.",
        );
    };
    if !root.is_dir() || root.file_type().is_symlink() {
        return unavailable(
            at,
            "A regular owner directory is required; symlinks were not followed.",
        );
    }
    let mut pending = vec![path.to_path_buf()];
    let mut bytes = 0u64;
    let mut entries = 0;
    let mut complete = true;
    'scan: while let Some(dir) = pending.pop() {
        let Ok(children) = fs::read_dir(dir) else {
            complete = false;
            continue;
        };
        for child in children {
            entries += 1;
            if entries > MAX_ENTRIES {
                complete = false;
                break 'scan;
            }
            let Ok(child) = child else {
                complete = false;
                continue;
            };
            let Ok(meta) = fs::symlink_metadata(child.path()) else {
                complete = false;
                continue;
            };
            if meta.file_type().is_symlink() {
                complete = false;
                continue;
            }
            if meta.is_dir() {
                pending.push(child.path());
            } else if meta.is_file() {
                match bytes.checked_add(meta.len()) {
                    Some(total) => bytes = total,
                    None => return unavailable(at, "The file-size sum overflowed."),
                }
            } else {
                complete = false;
            }
        }
    }
    ByteMeasurement {bytes:Some(bytes),observed_at:at,complete,explanation:if complete {"Read-only file-size scan; concurrent uploads can change this observation."} else {"Partial lower bound: unreadable/symlink entries or the 20,000-entry limit interrupted the scan."}.into()}
}
pub(super) fn memory_index(path: &Path, at: i64) -> ByteMeasurement {
    let measurement = directory(path, at);
    if !measurement.complete {
        tracing::debug!(reason = %measurement.explanation, "Memory index size was not fully measured");
    }
    measurement
}

pub(super) fn measure(
    sqlite: Option<PathBuf>,
    local: PathBuf,
    at: i64,
) -> (
    ByteMeasurement,
    ByteMeasurement,
    ByteMeasurement,
    ByteMeasurement,
) {
    let (main, wal, shm) = match sqlite {
        Some(path) => {
            let mut wal = path.as_os_str().to_os_string();
            wal.push("-wal");
            let mut shm = path.as_os_str().to_os_string();
            shm.push("-shm");
            (
                file(&path, at, false),
                file(Path::new(&wal), at, true),
                file(Path::new(&shm), at, true),
            )
        }
        None => (
            unavailable(at, "This supplied SQLite handle has no on-disk file."),
            unavailable(at, "No on-disk SQLite file."),
            unavailable(at, "No on-disk SQLite file."),
        ),
    };
    (main, wal, shm, directory(&local, at))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn measures_actual_bytes_and_reports_missing_without_fabricating_zero() {
        let root =
            std::env::temp_dir().join(format!("kanto-maintenance-size-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("blobs")).unwrap();
        fs::write(root.join("db"), [0u8; 23]).unwrap();
        fs::write(root.join("blobs/body"), [1u8; 31]).unwrap();
        let (db, wal, _, local) = measure(Some(root.join("db")), root.join("blobs"), 5);
        assert_eq!(db.bytes, Some(23));
        assert_eq!(local.bytes, Some(31));
        assert!(local.complete);
        assert_eq!(wal.bytes, Some(0));
        assert!(wal.explanation.contains("No sidecar"));
        assert!(measure(None, root.join("missing"), 6).3.bytes.is_none());
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn symlink_body_is_not_counted_or_followed() {
        let root =
            std::env::temp_dir().join(format!("kanto-maintenance-link-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("real"), [0u8; 7]).unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("link")).unwrap();
        let result = directory(&root, 1);
        assert_eq!(result.bytes, Some(7));
        assert!(!result.complete);
        fs::remove_dir_all(root).unwrap();
    }
}
