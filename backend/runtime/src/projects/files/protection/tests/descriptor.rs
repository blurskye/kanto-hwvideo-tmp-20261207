//! Actual Directory consumer probes, not guard-only constructor tests.
use super::*;
use crate::projects::listing;
use kanto_contracts::{
    projects::file_tree::{DirectoryTarget, ListDirectory},
    tools::project::*,
};
fn setup() -> (Fixture, std::sync::Arc<Directory>) {
    let fixture = Fixture::new();
    for name in ["private", "project"] {
        std::fs::create_dir(fixture.0.join(name)).unwrap();
    }
    std::fs::write(fixture.0.join("private/record"), "private 日本\r\n👩‍💻\n").unwrap();
    let protection =
        std::sync::Arc::new(ProtectedFiles::from_roots(&[fixture.0.join("private")]).unwrap());
    let directory = std::sync::Arc::new(
        fixture
            .directory("project")
            .with_protection(protection)
            .unwrap(),
    );
    (fixture, directory)
}
#[test]
fn actual_descriptor_read_page_list_search_glob_write_edit_deny_late_hardlinks() {
    let (f, directory) = setup();
    std::fs::hard_link(f.0.join("private/record"), f.0.join("project/alias")).unwrap();
    assert!(directory.read("alias").is_err());
    let range = crate::projects::read::PageRange::try_from(&ReadFile {
        path: "alias".into(),
        offset: 1,
        limit: 10,
    })
    .unwrap();
    assert!(directory.read_page("alias", range).is_err());
    let request = ListDirectory {
        target: DirectoryTarget {
            project_directory_id: "fixture".into(),
            path: String::new(),
        },
        cursor: None,
        limit: 1,
    };
    assert!(listing::scan(&directory, request).is_err());
    assert!(directory
        .search_files(&SearchFiles {
            pattern: "private".into(),
            path: ".".into(),
            include: None,
            max_results: 10,
            case_insensitive: false
        })
        .is_err());
    assert!(directory
        .find_files(&FindFiles {
            pattern: "*".into(),
            path: ".".into(),
            max_results: 10,
            max_depth: None
        })
        .is_err());
    assert!(directory.write("alias", "do not replace").is_err());
    {
        let _lease = directory.mutation_lease().unwrap();
        assert!(directory
            .write_file_locked("alias", "do not replace".into())
            .is_err());
    }
    assert!(directory
        .edit_files(&EditFiles {
            patch: "*** Update File: alias
-private 日本
+overwritten
*** End Patch"
                .into()
        })
        .is_err());
    assert_eq!(
        std::fs::read(f.0.join("private/record")).unwrap(),
        "private 日本\r\n👩‍💻\n".as_bytes()
    );
    assert!(!std::fs::read_dir(f.0.join("project")).unwrap().any(|e| e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".kanto-write-")));
}
#[test]
fn late_private_directory_rename_blocks_entries_and_create_before_any_mutation() {
    let (f, directory) = setup();
    std::fs::rename(f.0.join("private"), f.0.join("project/renamed-private")).unwrap();
    assert!(directory
        .find_files(&FindFiles {
            path: ".".into(),
            pattern: "*".into(),
            max_results: 10,
            max_depth: Some(1)
        })
        .is_err());
    assert!(directory.read("renamed-private/record").is_err());
    assert!(directory.write("new/child", "no create allowed").is_err());
    assert!(!f.0.join("project/new").exists());
    assert_eq!(
        std::fs::read(f.0.join("project/renamed-private/record")).unwrap(),
        "private 日本\r\n👩‍💻\n".as_bytes()
    );
}
#[test]
fn retained_open_descriptor_rejects_single_link_private_inode_after_physical_wait() {
    let (f, directory) = setup();
    let (ready, started) = std::sync::mpsc::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        // This represents the actual blocking Directory operation closure,
        // AFTER semaphore/lease/authority waits. Guard must live inside read.
        ready.send(()).unwrap();
        wait.recv().unwrap();
        directory.read("after-wait")
    });
    started.recv().unwrap();
    std::fs::rename(f.0.join("private/record"), f.0.join("project/after-wait")).unwrap();
    release.send(()).unwrap();
    assert!(worker.join().unwrap().is_err());
    assert_eq!(
        std::fs::read(f.0.join("project/after-wait")).unwrap(),
        "private 日本\r\n👩‍💻\n".as_bytes()
    );
}
#[test]
fn guarded_normal_read_create_edit_preserves_exact_bytes_and_original_project_handle() {
    let (f, directory) = setup();
    let original = " 保持\r\n👩‍💻e\u{301}\n\n";
    directory.write("nested/text", original).unwrap();
    assert_eq!(
        directory.read("nested/text").unwrap().as_bytes(),
        original.as_bytes()
    );
    let result = directory
        .edit_files(&EditFiles {
            patch: "*** Update File: nested/text
- 保持
+ 変更
*** End Patch"
                .into(),
        })
        .unwrap();
    assert!(result.ok());
    assert_eq!(result.applied[0].before.as_bytes(), original.as_bytes());
    assert_eq!(
        result.applied[0].after.as_bytes(),
        " 変更\r\n👩‍💻e\u{301}\n\n".as_bytes()
    );
    std::fs::rename(f.0.join("project"), f.0.join("retained-project")).unwrap();
    std::fs::create_dir(f.0.join("project")).unwrap();
    std::fs::write(f.0.join("project/replacement"), "unrelated").unwrap();
    assert_eq!(
        directory
            .find_files(&FindFiles {
                path: ".".into(),
                pattern: "*".into(),
                max_results: 10,
                max_depth: Some(1),
            })
            .unwrap(),
        "nested/"
    );
    assert_eq!(
        directory.read("nested/text").unwrap().as_bytes(),
        " 変更\r\n👩‍💻e\u{301}\n\n".as_bytes()
    );
    assert!(directory.read("replacement").is_err());
}
