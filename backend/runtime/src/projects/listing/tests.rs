use super::*;
use crate::storage::installed::DurableStore;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};
struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("kanto-file-tree-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn directory(&self) -> Directory {
        let path = self.0.to_str().unwrap();
        let (device, inode) = Directory::identity(path).unwrap();
        Directory::open(path, &device, &inode).unwrap()
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn request(path: &str) -> ListDirectory {
    ListDirectory {
        target: DirectoryTarget {
            project_directory_id: "grant".into(),
            path: path.into(),
        },
        cursor: None,
        limit: 2,
    }
}
fn page(result: DirectoryListing) -> DirectoryPage {
    match result {
        DirectoryListing::Page(page) => page,
        _ => panic!("expected page"),
    }
}
#[test]
fn raw_names_are_never_lossy_actionable_aliases_and_paths_remain_bounded() {
    use std::ffi::CString;
    let target = request("").target;
    assert_eq!(
        entry_name(&CString::new(vec![255]).unwrap(), &target),
        Err(Omission::NonUtf8)
    );
    assert_eq!(
        entry_name(&CString::new("bad\nname").unwrap(), &target),
        Err(Omission::UnsafeName)
    );
    assert_eq!(
        entry_name(&CString::new("../outside").unwrap(), &target),
        Err(Omission::UnsafeName)
    );
    assert_eq!(
        entry_name(&CString::new("日本.rs").unwrap(), &target),
        Ok("日本.rs")
    );
    let target = DirectoryTarget {
        path: format!("{}a", "a/".repeat(2047)),
        ..target
    };
    assert!(target.valid());
    assert_eq!(
        entry_name(&CString::new("b").unwrap(), &target),
        Err(Omission::UnsafeName)
    );
}
#[test]
fn root_listing_pages_include_unchanged_hidden_files_and_explicit_symlinks() {
    use std::os::unix::{ffi::OsStringExt, fs::symlink};
    let root = Root::new();
    std::fs::create_dir(root.0.join("src")).unwrap();
    std::fs::write(root.0.join("unchanged"), "saved").unwrap();
    std::fs::write(root.0.join(".hidden"), "").unwrap();
    symlink("src", root.0.join("link")).unwrap();
    // Some case-folded/encoding-enforcing fixture filesystems reject non-UTF8
    // creation outright. Do not mistake that host capability for listing data.
    let non_utf8 = match std::fs::write(root.0.join(std::ffi::OsString::from_vec(vec![255])), "") {
        Ok(()) => 1,
        Err(error) if error.raw_os_error() == Some(rustix::io::Errno::ILSEQ.raw_os_error()) => {
            eprintln!("Fixture filesystem rejects non-UTF8 names (EILSEQ); physical omission case unavailable here.");
            0
        }
        Err(error) => panic!("non-UTF8 fixture creation failed: {error}"),
    };
    std::fs::write(root.0.join("bad\nname"), "").unwrap();
    let dir = root.directory();
    let first = page(scan(&dir, request("")).unwrap());
    assert_eq!(
        first
            .entries
            .iter()
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>(),
        [".hidden", "link"]
    );
    assert_eq!(first.entries[1].kind, EntryKind::Symlink);
    assert_eq!(first.skipped_non_utf8, non_utf8);
    assert_eq!(first.skipped_unsafe_names, 1);
    let second = page(
        scan(
            &dir,
            ListDirectory {
                cursor: first.next_cursor.clone(),
                ..request("")
            },
        )
        .unwrap(),
    );
    assert_eq!(
        second
            .entries
            .iter()
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>(),
        ["src", "unchanged"]
    );
    assert!(second.next_cursor.is_none());
    assert!(!second.scan_truncated);
    std::fs::write(root.0.join("new"), "").unwrap();
    assert_eq!(
        scan(
            &dir,
            ListDirectory {
                cursor: first.next_cursor,
                ..request("")
            }
        )
        .unwrap(),
        DirectoryListing::StaleCursor
    );
    assert!(page(scan(&dir, request("src")).unwrap()).entries.is_empty());
}
#[test]
fn no_symlink_component_traversal_or_replaced_root_acquires_listing_authority() {
    use std::os::unix::fs::symlink;
    let root = Root::new();
    let outside = Root::new();
    symlink(&outside.0, root.0.join("escape")).unwrap();
    assert!(scan(&root.directory(), request("escape")).is_err());
    assert!(scan(&root.directory(), request("../")).is_err());
    let path = root.0.to_str().unwrap();
    let (device, inode) = Directory::identity(path).unwrap();
    let moved = root
        .0
        .join("../")
        .join(format!("moved-{}", uuid::Uuid::new_v4()));
    std::fs::rename(&root.0, &moved).unwrap();
    std::fs::create_dir(&root.0).unwrap();
    assert!(Directory::open(path, &device, &inode).is_err());
    std::fs::remove_dir_all(moved).unwrap();
}
#[test]
fn scan_limit_remains_explicit_even_on_the_last_page() {
    let root = Root::new();
    for i in 0..MAX_SCAN_ENTRIES + 1 {
        std::fs::write(root.0.join(format!("{i:05}")), "").unwrap();
    }
    let dir = root.directory();
    let mut req = ListDirectory {
        limit: MAX_PAGE_ENTRIES,
        ..request("")
    };
    let mut count = 0;
    loop {
        let result = page(scan(&dir, req.clone()).unwrap());
        assert!(result.scan_truncated);
        count += result.entries.len();
        let Some(cursor) = result.next_cursor else {
            break;
        };
        req.cursor = Some(cursor);
    }
    assert_eq!(count, MAX_SCAN_ENTRIES);
}
async fn fixture() -> (Root, RuntimeResources, Principal, ListDirectory) {
    let root = Root::new();
    let project = root.0.join("project");
    std::fs::create_dir(&project).unwrap();
    std::fs::write(project.join("file"), "").unwrap();
    let store = DurableStore::connect("sqlite::memory:").await.unwrap();
    store.migrate().await.unwrap();
    store
        .identity()
        .create_initial_admin("owner", "Owner", "fixture-hash", 1)
        .await
        .unwrap();
    let principal = Principal::verified("owner".into(), "admin".into());
    let projects = Projects::new(store.database.clone());
    let grant = projects
        .register(&principal, project.to_str().unwrap())
        .await
        .unwrap();
    let resources = RuntimeResources::from_store(store, &root.0.join("installation")).unwrap();
    let request = ListDirectory {
        target: DirectoryTarget {
            project_directory_id: grant.id,
            path: "".into(),
        },
        ..request("")
    };
    (root, resources, principal, request)
}
fn live() -> LiveAuthority {
    Arc::new(|| Box::pin(async { Ok(()) }))
}
#[tokio::test]
async fn only_current_owner_role_and_grant_can_disclose_an_exact_directory() {
    let (_root, resources, owner, request) = fixture().await;
    assert_eq!(
        page(
            list(&resources, &owner, request.clone(), live())
                .await
                .unwrap()
        )
        .entries[0]
            .name,
        "file"
    );
    let pool = resources.store.database.sqlite_pool().unwrap();
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('other','other','admin',true,1,1)").execute(pool).await.unwrap();
    let other = Principal::verified("other".into(), "admin".into());
    assert!(list(&resources, &other, request.clone(), live())
        .await
        .is_err());
    sqlx::query("update users set role='member' where id='owner'")
        .execute(pool)
        .await
        .unwrap();
    assert!(list(&resources, &owner, request, live()).await.is_err());
}
#[tokio::test]
async fn revocation_during_the_read_is_rechecked_before_disclosure() {
    for boundary in [1, 2, 3] {
        let (_root, resources, owner, request) = fixture().await;
        let calls = Arc::new(AtomicUsize::new(0));
        let check: LiveAuthority = Arc::new(move || {
            let calls = Arc::clone(&calls);
            Box::pin(async move {
                ensure!(
                    calls.fetch_add(1, Ordering::SeqCst) != boundary,
                    "session revoked"
                );
                Ok(())
            })
        });
        assert!(list(&resources, &owner, request, check).await.is_err());
    }
    for boundary in [1, 2] {
        let (_root, resources, owner, request) = fixture().await;
        let calls = Arc::new(AtomicUsize::new(0));
        let db = resources.store.database.clone();
        let check: LiveAuthority = Arc::new(move || {
            let calls = Arc::clone(&calls);
            let db = db.clone();
            Box::pin(async move {
                if calls.fetch_add(1, Ordering::SeqCst) == boundary {
                    sqlx::query("delete from workspaces where principal_id='owner'")
                        .execute(db.sqlite_pool().unwrap())
                        .await?;
                }
                Ok(())
            })
        });
        assert!(list(&resources, &owner, request, check).await.is_err());
    }
}
