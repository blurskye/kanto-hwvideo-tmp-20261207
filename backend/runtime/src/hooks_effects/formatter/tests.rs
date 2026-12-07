use super::*;
use kanto_contracts::projects::editor::{FileRevision, FileTarget};
struct Temp(std::path::PathBuf);
impl Temp {
    fn new() -> (Self, Arc<Directory>) {
        let root = std::env::temp_dir().join(format!("kanto-hook-format-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let (dev, ino) = Directory::identity(root.to_str().unwrap()).unwrap();
        let directory = Arc::new(Directory::open(root.to_str().unwrap(), &dev, &ino).unwrap());
        (Self(root), directory)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn input(content: &str) -> FileSnapshot {
    FileSnapshot {
        target: FileTarget {
            project_directory_id: "directory".into(),
            path: "file.rs".into(),
        },
        revision: FileRevision(revision(content)),
        content: content.into(),
    }
}
#[tokio::test]
async fn isolated_formatter_publication_uses_checkout_and_keeps_concurrent_edits() {
    let fixture = crate::storage::db::test_support::Fixture::sqlite().await;
    crate::storage::db::test_support::seed_user(&fixture.database, "owner").await;
    let root = fixture.root.join("project");
    std::fs::create_dir_all(root.join("checkout")).unwrap();
    std::fs::write(root.join("file.rs"), "project root").unwrap();
    std::fs::write(root.join("checkout/file.rs"), "worker edit").unwrap();
    let principal = crate::identity::Principal::verified("owner".into(), "admin".into());
    let projects = Projects::new(fixture.database.clone());
    let project = projects
        .register(&principal, root.to_str().unwrap())
        .await
        .unwrap();
    let directory =
        crate::hooks::effect_directory(&projects, "owner", &project.id, Some("checkout"))
            .await
            .unwrap();
    let mut captured = input("worker edit");
    captured.target.project_directory_id = project.id;
    let _lock = directory.mutation_lease().unwrap();
    assert_eq!(
        guarded_publish(&directory, &captured, "formatted").unwrap(),
        HookEffectResult::Formatted
    );
    assert_eq!(
        std::fs::read_to_string(root.join("file.rs")).unwrap(),
        "project root"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("checkout/file.rs")).unwrap(),
        "formatted"
    );
    std::fs::write(root.join("checkout/file.rs"), "concurrent edit").unwrap();
    assert_eq!(
        guarded_publish(&directory, &captured, "stale formatting").unwrap(),
        HookEffectResult::VersionConflict
    );
    assert_eq!(
        std::fs::read_to_string(root.join("checkout/file.rs")).unwrap(),
        "concurrent edit"
    );
    std::fs::remove_dir_all(fixture.root).unwrap();
}

#[test]
fn managed_formatter_publishes_exact_bytes_when_disk_still_matches_capture() {
    let (_root, directory) = Temp::new();
    let original = "日本\r\né\n\n";
    let proposed = "  日本\r\né\n\n";
    directory.write("file.rs", original).unwrap();
    let _lease = directory.mutation_lease().unwrap();
    assert_eq!(
        guarded_publish(&directory, &input(original), proposed).unwrap(),
        HookEffectResult::Formatted
    );
    assert_eq!(
        guarded_publish(&directory, &input(proposed), proposed).unwrap(),
        HookEffectResult::Passed
    );
    assert_eq!(
        directory.read("file.rs").unwrap().as_bytes(),
        proposed.as_bytes()
    );
}
#[test]
fn changed_disk_before_publication_is_a_conflict_and_keeps_newer_bytes() {
    let (_root, directory) = Temp::new();
    directory.write("file.rs", "newer 日本\r\n").unwrap();
    let _lease = directory.mutation_lease().unwrap();
    assert_eq!(
        guarded_publish(&directory, &input("original\r\n"), "formatted").unwrap(),
        HookEffectResult::VersionConflict
    );
    assert_eq!(directory.read("file.rs").unwrap(), "newer 日本\r\n");
}
#[test]
fn formatter_protocol_is_exact_and_never_accepts_extra_diagnostic_fields_as_file_content() {
    let valid = r#"{"schema_version":1,"formatted_content":"日本\r\né\n"}"#;
    let output = parse_output(valid, false, false).unwrap();
    assert_eq!(
        output.formatted_content.as_bytes(),
        "日本\r\né\n".as_bytes()
    );
    assert!(parse_output(
        r#"{"schema_version":1,"formatted_content":"x","stdout":"fixture-secret"}"#,
        false,
        false,
    )
    .is_err());
    assert!(parse_output(
        r#"{"schema_version":2,"formatted_content":"x"}"#,
        false,
        false,
    )
    .is_err());
    assert!(parse_output(valid, true, false).is_err());
    assert!(parse_output(valid, false, true).is_err());

    let full = serde_json::json!({
        "schema_version": 1,
        "formatted_content": "\u{0001}".repeat(MAX_FILE_BYTES),
    })
    .to_string();
    assert_eq!(
        parse_output(&full, false, false)
            .unwrap()
            .formatted_content
            .len(),
        MAX_FILE_BYTES
    );
    let oversized = " ".repeat(command::FORMATTER_STDOUT_LIMIT) + valid;
    assert!(parse_output(&oversized, false, false).is_err());
}
