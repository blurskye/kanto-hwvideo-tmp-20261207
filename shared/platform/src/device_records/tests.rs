//! Linux owner fixtures in a private directory below non-writable ancestors
//! (KANTO_DEVICE_RECORD_TEST_ROOT, or beside the test binary). Never /tmp.
use super::write::{Operations, System};
use super::*;
use std::{
    cell::{Cell, RefCell},
    ffi::OsStr,
    fs::{self, DirBuilder},
    io::Read,
    os::unix::fs::{symlink, DirBuilderExt, MetadataExt, PermissionsExt},
    sync::atomic::{AtomicU64, Ordering},
};

struct Fixture {
    path: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = std::env::var_os("KANTO_DEVICE_RECORD_TEST_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::current_exe()
                    .unwrap()
                    .parent()
                    .unwrap()
                    .to_owned()
            });
        let base = base.canonicalize().expect("existing fixture parent");
        // Validate the physical parent and all its ancestors without chmod.
        Root::capture(&base).expect("fixture base must have protected physical ancestors");
        let path = base.join(format!(
            "records-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .expect("exclusive disposable fixture creation");
        Self { path }
    }
    fn root(&self) -> Root {
        Root::capture(&self.path).unwrap()
    }
    fn bytes(&self, name: &str) -> Vec<u8> {
        fs::read(self.path.join(name)).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}
fn private_file(path: &Path, bytes: &[u8]) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(bytes).unwrap();
}
fn temp_count(path: &Path) -> usize {
    fs::read_dir(path)
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".device-record-")
        })
        .count()
}

#[test]
fn bounded_exact_bytes_restart_and_unrelated_records_are_preserved() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let record = Path::new(
        "private-chat-drafts-v1/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/p-616c696365/drafts.json",
    );
    let mut bytes = "日本語\r\nemoji 👩🏽‍💻\ncombining e\u{301}\rliteral [cursor]\n"
        .as_bytes()
        .to_vec();
    bytes.resize(MAX_RECORD_BYTES, b'x');
    root.write(
        Path::new("appearance.json"),
        b"ordinary existing bytes",
        4096,
    )
    .unwrap();
    root.write(record, &bytes, MAX_RECORD_BYTES).unwrap();
    let mut directory = fixture.path.clone();
    for component in record.parent().unwrap().components() {
        directory.push(component);
        assert_eq!(
            fs::metadata(&directory).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(&directory).unwrap().uid(),
            rustix::process::geteuid().as_raw()
        );
    }
    assert_eq!(root.read(record, MAX_RECORD_BYTES).unwrap().unwrap(), bytes);
    drop(root);
    let restarted = fixture.root();
    assert_eq!(
        restarted.read(record, MAX_RECORD_BYTES).unwrap().unwrap(),
        bytes
    );
    assert_eq!(fixture.bytes("appearance.json"), b"ordinary existing bytes");
    assert_eq!(
        fs::metadata(fixture.path.join(record))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let mut oversized = bytes.clone();
    oversized.push(b'y');
    let error = restarted
        .write(record, &oversized, MAX_RECORD_BYTES)
        .unwrap_err();
    assert_eq!(error.publication, Publication::NotPublished);
    assert_eq!(error.cause, RecordError::Oversized);
    assert_eq!(fs::read(fixture.path.join(record)).unwrap(), bytes);
    assert!(restarted
        .write(Path::new("appearance.json"), &[b'a'; 4097], 4096)
        .is_err());
    assert_eq!(fixture.bytes("appearance.json"), b"ordinary existing bytes");
}

#[test]
fn missing_reads_do_not_create_roots_or_other_owner_addresses() {
    let fixture = Fixture::new();
    let missing = fixture.path.join("missing/app");
    let root = Root::capture(&missing).unwrap();
    assert_eq!(
        root.read(Path::new("private/bob/drafts.json"), MAX_RECORD_BYTES)
            .unwrap(),
        None
    );
    assert!(!fixture.path.join("missing").exists());
    let root = fixture.root();
    root.write(
        Path::new("private/alice/drafts.json"),
        b"alice",
        MAX_RECORD_BYTES,
    )
    .unwrap();
    assert_eq!(
        root.read(Path::new("private/bob/drafts.json"), MAX_RECORD_BYTES)
            .unwrap(),
        None
    );
    assert!(!fixture.path.join("private/bob").exists());
}

#[test]
fn search_only_ancestors_keep_durable_io_bound_to_the_existing_private_root() {
    let fixture = Fixture::new();
    let parent = fixture.path.join("search-only");
    let app = parent.join("app");
    DirBuilder::new().mode(0o700).create(&parent).unwrap();
    DirBuilder::new().mode(0o700).create(&app).unwrap();
    private_file(&app.join("record"), b"original private bytes");
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o300)).unwrap();
    let root = Root::capture(&app).unwrap();
    // A normal non-root VPS test exercises the actual EACCES -> O_PATH open.
    if rustix::process::geteuid().as_raw() != 0 {
        assert!(root.lock().unwrap().absolute.iter().any(|directory| {
            rustix::fs::fcntl_getfl(&*directory.file)
                .unwrap()
                .contains(rustix::fs::OFlags::PATH)
        }));
    }
    assert_eq!(
        root.read(Path::new("record"), 4096).unwrap().unwrap(),
        b"original private bytes"
    );
    root.write(Path::new("record"), b"first durable update", 4096)
        .unwrap();
    let held = fixture.path.join("held-parent");
    fs::rename(&parent, &held).unwrap();
    DirBuilder::new().mode(0o700).create(&parent).unwrap();
    DirBuilder::new()
        .mode(0o700)
        .create(parent.join("app"))
        .unwrap();
    private_file(&parent.join("app/record"), b"replacement stays untouched");
    root.write(
        Path::new("record"),
        b"still the captured private root",
        4096,
    )
    .unwrap();
    assert_eq!(
        root.read(Path::new("record"), 4096).unwrap().unwrap(),
        b"still the captured private root"
    );
    fs::set_permissions(&held, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        fs::read(held.join("app/record")).unwrap(),
        b"still the captured private root"
    );
    assert_eq!(
        fs::read(parent.join("app/record")).unwrap(),
        b"replacement stays untouched"
    );
}

#[test]
fn search_only_ancestors_refuse_creating_a_record_folder() {
    // A search-only ancestor opens as a path handle that cannot be synced, so
    // nothing may be created through it.
    let fixture = Fixture::new();
    let parent = fixture.path.join("search-only");
    DirBuilder::new().mode(0o700).create(&parent).unwrap();
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o300)).unwrap();
    let root = Root::capture(&parent.join("app")).unwrap();
    assert!(root
        .write(Path::new("drafts.json"), b"draft", MAX_RECORD_BYTES)
        .is_err());
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!parent.join("app").exists());
}

#[test]
fn unsafe_record_paths_are_refused_but_configured_directory_symlinks_resolve() {
    let fixture = Fixture::new();
    let root = fixture.root();
    private_file(&fixture.path.join("outside"), b"outside original\r\n");
    for bad in [
        "../outside",
        "./outside",
        "child/../outside",
        "child/./outside",
        "/outside",
        "",
        "a\0b",
    ] {
        assert!(root.read(Path::new(bad), 4096).is_err(), "{bad:?}");
        assert!(
            root.write(Path::new(bad), b"replacement", 4096).is_err(),
            "{bad:?}"
        );
    }
    assert!(Root::capture(&fixture.path.join("./root")).is_err());
    assert!(Root::capture(&fixture.path.join("../root")).is_err());
    assert!(Root::capture(Path::new("relative-root")).is_err());
    assert!(Root::capture(Path::new("/")).is_err());
    symlink(
        fixture.path.join("outside"),
        fixture.path.join("record-link"),
    )
    .unwrap();
    assert!(root.read(Path::new("record-link"), 4096).is_err());
    assert!(root
        .write(Path::new("record-link"), b"replacement", 4096)
        .is_err());
    symlink(&fixture.path, fixture.path.join("directory-link")).unwrap();
    let linked = Root::capture(&fixture.path.join("directory-link/app")).unwrap();
    assert_eq!(linked.read(Path::new("settings"), 4096).unwrap(), None);
    linked
        .write(Path::new("settings"), b"linked settings", 4096)
        .unwrap();
    assert_eq!(
        fs::read(fixture.path.join("app/settings")).unwrap(),
        b"linked settings"
    );
    assert!(root
        .read(Path::new("directory-link/outside"), 4096)
        .is_err());
    assert!(root
        .write(Path::new("directory-link/outside"), b"replacement", 4096)
        .is_err());
    assert_eq!(fixture.bytes("outside"), b"outside original\r\n");
    assert!(fs::symlink_metadata(fixture.path.join("record-link"))
        .unwrap()
        .file_type()
        .is_symlink());
}

#[test]
fn hardlinks_nonregular_nonprivate_and_oversized_destinations_keep_original_bytes() {
    let fixture = Fixture::new();
    let root = fixture.root();
    private_file(&fixture.path.join("outside"), b"outside hardlink bytes");
    fs::hard_link(fixture.path.join("outside"), fixture.path.join("linked")).unwrap();
    assert_eq!(
        root.read(Path::new("linked"), 4096).unwrap_err(),
        RecordError::MultipleLinks
    );
    assert_eq!(
        root.write(Path::new("linked"), b"new", 4096)
            .unwrap_err()
            .cause,
        RecordError::MultipleLinks
    );
    assert_eq!(fixture.bytes("outside"), b"outside hardlink bytes");
    DirBuilder::new()
        .mode(0o700)
        .create(fixture.path.join("directory-record"))
        .unwrap();
    assert!(root.read(Path::new("directory-record"), 4096).is_err());
    assert!(root
        .write(Path::new("directory-record"), b"new", 4096)
        .is_err());
    rustix::fs::mkfifoat(
        &*root.lock().unwrap().absolute.last().unwrap().file,
        "fifo-record",
        rustix::fs::Mode::from_raw_mode(0o600),
    )
    .unwrap();
    assert_eq!(
        root.read(Path::new("fifo-record"), 4096).unwrap_err(),
        RecordError::NonRegular
    );
    assert!(root.write(Path::new("fifo-record"), b"new", 4096).is_err());
    private_file(&fixture.path.join("nonprivate"), b"legacy user bytes");
    fs::set_permissions(
        fixture.path.join("nonprivate"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert_eq!(
        root.read(Path::new("nonprivate"), 4096).unwrap_err(),
        RecordError::FileProtectionRequired
    );
    assert!(root.write(Path::new("nonprivate"), b"new", 4096).is_err());
    assert_eq!(fixture.bytes("nonprivate"), b"legacy user bytes");
    assert_eq!(
        fs::metadata(fixture.path.join("nonprivate"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o644
    );
    private_file(&fixture.path.join("oversized"), &[b'x'; 4097]);
    assert_eq!(
        root.read(Path::new("oversized"), 4096).unwrap_err(),
        RecordError::Oversized
    );
    assert!(root.write(Path::new("oversized"), b"new", 4096).is_err());
    assert_eq!(fixture.bytes("oversized"), vec![b'x'; 4097]);
    assert_eq!(temp_count(&fixture.path), 0);
}

#[test]
fn unsafe_directories_refuse_but_owned_readable_legacy_directories_recover_in_place() {
    let fixture = Fixture::new();
    let legacy = fixture.path.join("legacy");
    DirBuilder::new().mode(0o755).create(&legacy).unwrap();
    fs::set_permissions(&legacy, fs::Permissions::from_mode(0o755)).unwrap();
    private_file(&legacy.join("record"), b"legacy exact\r\n");
    let inode = fs::metadata(&legacy).unwrap().ino();
    let root = Root::capture(&legacy).unwrap();
    assert_eq!(
        root.read(Path::new("record"), 4096).unwrap().unwrap(),
        b"legacy exact\r\n"
    );
    assert_eq!(fs::metadata(&legacy).unwrap().ino(), inode);
    assert_eq!(
        fs::metadata(&legacy).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(&fixture.path).unwrap().permissions().mode() & 0o777,
        0o700
    );
    root.write(Path::new("record"), b"protected replacement", 4096)
        .unwrap();
    let legacy_child = legacy.join("old-child");
    DirBuilder::new().mode(0o755).create(&legacy_child).unwrap();
    fs::set_permissions(&legacy_child, fs::Permissions::from_mode(0o755)).unwrap();
    private_file(&legacy_child.join("record"), b"child legacy exact");
    assert_eq!(
        root.read(Path::new("old-child/record"), 4096)
            .unwrap()
            .unwrap(),
        b"child legacy exact"
    );
    assert_eq!(
        fs::metadata(&legacy_child).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let unsafe_dir = fixture.path.join("unsafe");
    DirBuilder::new().mode(0o700).create(&unsafe_dir).unwrap();
    private_file(&unsafe_dir.join("record"), b"unsafe preserved");
    fs::set_permissions(&unsafe_dir, fs::Permissions::from_mode(0o777)).unwrap();
    assert!(matches!(
        Root::capture(&unsafe_dir),
        Err(RecordError::WritableDirectory)
    ));
    assert!(matches!(
        Root::capture(&unsafe_dir.join("app")),
        Err(RecordError::WritableDirectory)
    ));
    assert_eq!(
        fs::read(unsafe_dir.join("record")).unwrap(),
        b"unsafe preserved"
    );
    assert_eq!(
        fs::metadata(&unsafe_dir).unwrap().permissions().mode() & 0o777,
        0o777
    );
    // Even sticky root-owned /tmp isn't an accepted private-record ancestor.
    assert!(Root::capture(Path::new("/tmp/device-record-must-not-be-created")).is_err());
}

#[test]
fn captured_directory_protection_is_rechecked_before_reads_and_new_publication() {
    let fixture = Fixture::new();
    let root = fixture.root();
    root.write(
        Path::new("private/record"),
        b"original captured bytes",
        4096,
    )
    .unwrap();
    fs::set_permissions(
        fixture.path.join("private"),
        fs::Permissions::from_mode(0o777),
    )
    .unwrap();
    assert_eq!(
        root.read(Path::new("private/record"), 4096).unwrap_err(),
        RecordError::WritableDirectory
    );
    assert_eq!(
        root.write(Path::new("private/record"), b"new", 4096)
            .unwrap_err()
            .publication,
        Publication::NotPublished
    );
    assert_eq!(fixture.bytes("private/record"), b"original captured bytes");
    assert_eq!(
        fs::metadata(fixture.path.join("private"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o777
    );
    fs::set_permissions(&fixture.path, fs::Permissions::from_mode(0o777)).unwrap();
    assert!(root.read(Path::new("missing"), 4096).is_err());
    assert!(root.write(Path::new("missing"), b"new", 4096).is_err());
    assert!(!fixture.path.join("missing").exists());
}

#[test]
fn held_root_and_descendant_rebinds_never_substitute_current_paths() {
    let fixture = Fixture::new();
    let app = fixture.path.join("app");
    DirBuilder::new().mode(0o700).create(&app).unwrap();
    let root = Root::capture(&app).unwrap();
    root.write(Path::new("private/alice/record"), b"old", 4096)
        .unwrap();
    let original = fixture.path.join("original-app");
    fs::rename(&app, &original).unwrap();
    DirBuilder::new().mode(0o700).create(&app).unwrap();
    private_file(&app.join("outside"), b"rebound app outside bytes");
    root.write(
        Path::new("private/alice/record"),
        b"new in captured root",
        4096,
    )
    .unwrap();
    assert_eq!(
        fs::read(original.join("private/alice/record")).unwrap(),
        b"new in captured root"
    );
    assert_eq!(
        fs::read(app.join("outside")).unwrap(),
        b"rebound app outside bytes"
    );
    assert!(!app.join("private").exists());
    fs::rename(original.join("private/alice"), original.join("held-alice")).unwrap();
    DirBuilder::new()
        .mode(0o700)
        .create(original.join("private/alice"))
        .unwrap();
    private_file(
        &original.join("private/alice/record"),
        b"rebound descendant bytes",
    );
    root.write(Path::new("private/alice/record"), b"held descendant", 4096)
        .unwrap();
    assert_eq!(
        fs::read(original.join("held-alice/record")).unwrap(),
        b"held descendant"
    );
    assert_eq!(
        fs::read(original.join("private/alice/record")).unwrap(),
        b"rebound descendant bytes"
    );
    assert_eq!(
        root.read(Path::new("private/alice/record"), 4096)
            .unwrap()
            .unwrap(),
        b"held descendant"
    );
}

#[test]
fn missing_root_retains_original_existing_parent_on_rebind() {
    let fixture = Fixture::new();
    let parent = fixture.path.join("parent");
    DirBuilder::new().mode(0o700).create(&parent).unwrap();
    let root = Root::capture(&parent.join("missing/app")).unwrap();
    let held_parent = fixture.path.join("held-parent");
    fs::rename(&parent, &held_parent).unwrap();
    DirBuilder::new().mode(0o700).create(&parent).unwrap();
    root.write(Path::new("record"), b"captured parent only", 4096)
        .unwrap();
    assert_eq!(
        fs::read(held_parent.join("missing/app/record")).unwrap(),
        b"captured parent only"
    );
    assert!(!parent.join("missing").exists());
}

#[test]
fn already_open_reader_retains_complete_old_inode_after_atomic_replacement() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let old = "old 日本語\r\n".repeat(180);
    let new = "new 👩🏽‍💻\n".repeat(180);
    root.write(Path::new("record"), old.as_bytes(), 4096)
        .unwrap();
    let mut reader = fs::File::open(fixture.path.join("record")).unwrap();
    let old_inode = reader.metadata().unwrap().ino();
    root.write(Path::new("record"), new.as_bytes(), 4096)
        .unwrap();
    let mut retained = Vec::new();
    reader.read_to_end(&mut retained).unwrap();
    assert_eq!(retained, old.as_bytes());
    assert_ne!(
        old_inode,
        fs::metadata(fixture.path.join("record")).unwrap().ino()
    );
    assert_eq!(
        root.read(Path::new("record"), 4096).unwrap().unwrap(),
        new.as_bytes()
    );
}

#[derive(Default)]
struct Faults {
    file_sync: bool,
    rename: bool,
    rename_after: bool,
    directory_sync_failure: Option<usize>,
    directory_sync_inodes: RefCell<Vec<u64>>,
    cleanup: bool,
    renames: Cell<usize>,
}
impl Operations for Faults {
    fn sync_file(&self, file: &File) -> Result<(), RecordError> {
        if self.file_sync {
            Err(RecordError::Io(std::io::ErrorKind::Other))
        } else {
            System.sync_file(file)
        }
    }
    fn rename(
        &self,
        directory: &directory::Directory,
        temporary: &OsStr,
        destination: &OsStr,
    ) -> Result<(), RecordError> {
        self.renames.set(self.renames.get() + 1);
        if self.rename {
            return Err(RecordError::Io(std::io::ErrorKind::Other));
        }
        System.rename(directory, temporary, destination)?;
        if self.rename_after {
            Err(RecordError::Io(std::io::ErrorKind::Other))
        } else {
            Ok(())
        }
    }
    fn sync_directory(&self, directory: &directory::Directory) -> Result<(), RecordError> {
        let mut inodes = self.directory_sync_inodes.borrow_mut();
        inodes.push(directory.file.metadata().unwrap().ino());
        if self.directory_sync_failure == Some(inodes.len()) {
            Err(RecordError::Io(std::io::ErrorKind::Other))
        } else {
            System.sync_directory(directory)
        }
    }
    fn unlink(
        &self,
        directory: &directory::Directory,
        temporary: &OsStr,
    ) -> Result<(), RecordError> {
        if self.cleanup {
            Err(RecordError::Io(std::io::ErrorKind::Other))
        } else {
            System.unlink(directory, temporary)
        }
    }
}

#[test]
fn pre_rename_file_sync_fault_retains_previous_bytes_and_cleans_only_temp() {
    for faults in [Faults {
        file_sync: true,
        ..Default::default()
    }] {
        let fixture = Fixture::new();
        let root = fixture.root();
        root.write(Path::new("record"), b"previous", 4096).unwrap();
        private_file(
            &fixture.path.join(".device-record-user-owned.tmp"),
            b"unrelated temp-like entry",
        );
        let failure = root
            .write_inner(Path::new("record"), b"new", 4096, Some(4096), &faults)
            .unwrap_err();
        assert_eq!(failure.publication, Publication::NotPublished);
        assert_eq!(failure.cleanup, Cleanup::Removed);
        assert_eq!(fixture.bytes("record"), b"previous");
        assert_eq!(
            fixture.bytes(".device-record-user-owned.tmp"),
            b"unrelated temp-like entry"
        );
        assert_eq!(temp_count(&fixture.path), 1);
    }
}

#[test]
fn rename_errors_allow_reload_and_retry_on_the_same_root() {
    for applied in [false, true] {
        let fixture = Fixture::new();
        let root = fixture.root();
        root.write(Path::new("record"), b"previous", 4096).unwrap();
        let faults = Faults {
            rename: !applied,
            rename_after: applied,
            ..Default::default()
        };
        let failure = root
            .write_inner(Path::new("record"), b"intended", 4096, Some(4096), &faults)
            .unwrap_err();
        assert_eq!(
            failure.publication,
            if applied {
                Publication::PublishedDurabilityUnknown
            } else {
                Publication::NotPublished
            }
        );
        assert_eq!(
            failure.cleanup,
            if applied {
                Cleanup::NotNeeded
            } else {
                Cleanup::Removed
            }
        );
        assert_eq!(
            fixture.bytes("record"),
            if applied {
                &b"intended"[..]
            } else {
                &b"previous"[..]
            }
        );
        assert_eq!(temp_count(&fixture.path), 0);
        assert_eq!(
            root.read(Path::new("record"), 4096).unwrap().unwrap(),
            if applied {
                &b"intended"[..]
            } else {
                &b"previous"[..]
            }
        );
        assert_eq!(faults.renames.get(), 1);
        root.write(Path::new("record"), b"retry", 4096).unwrap();
        assert_eq!(
            root.read(Path::new("record"), 4096).unwrap().unwrap(),
            b"retry"
        );
    }
}

#[test]
fn post_rename_sync_fault_is_uncertain_and_reconciliation_never_replays() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let record = Path::new("nested/record");
    let faults = Faults {
        directory_sync_failure: Some(2),
        ..Default::default()
    };
    let failure = root
        .write_inner(record, b"new", 4096, Some(4096), &faults)
        .unwrap_err();
    assert_eq!(failure.publication, Publication::PublishedDurabilityUnknown);
    assert_eq!(failure.cleanup, Cleanup::NotNeeded);
    assert_eq!(fs::read(fixture.path.join(record)).unwrap(), b"new");
    assert!(!failure
        .to_string()
        .contains("previous setting was retained"));
    assert_eq!(faults.renames.get(), 1);
    assert_eq!(
        *faults.directory_sync_inodes.borrow(),
        [
            fs::metadata(fixture.path.join("nested")).unwrap().ino(),
            fs::metadata(&fixture.path).unwrap().ino(),
        ]
    );
    let inode = fs::metadata(fixture.path.join(record)).unwrap().ino();
    let blocked = root.write_text(record, "newer", 4096).unwrap_err();
    assert_eq!(blocked.publication, Publication::PublishedDurabilityUnknown);
    assert_eq!(blocked.cause, RecordError::UncertainPublication);
    assert_eq!(faults.renames.get(), 1);
    assert!(root.reconcile(record, b"wrong", 4096).is_err());
    root.reconcile(record, b"new", 4096).unwrap();
    assert_eq!(
        fs::metadata(fixture.path.join(record)).unwrap().ino(),
        inode
    );
    assert_eq!(faults.renames.get(), 1);
    let faults = Faults {
        directory_sync_failure: Some(1),
        ..Default::default()
    };
    root.write_inner(record, b"reloaded", 4096, Some(4096), &faults)
        .unwrap_err();
    assert_eq!(
        root.read_text(record, 4096).unwrap().as_deref(),
        Some("reloaded")
    );
    root.write(record, b"next", 4096).unwrap();
    assert_eq!(fs::read(fixture.path.join(record)).unwrap(), b"next");
}

#[test]
fn failed_temp_cleanup_is_distinct_and_never_erases_unrelated_entries() {
    let fixture = Fixture::new();
    let root = fixture.root();
    root.write(Path::new("record"), b"previous", 4096).unwrap();
    private_file(&fixture.path.join("unrelated"), b"outside retained");
    let faults = Faults {
        file_sync: true,
        cleanup: true,
        ..Default::default()
    };
    let failure = root
        .write_inner(Path::new("record"), b"new", 4096, Some(4096), &faults)
        .unwrap_err();
    assert_eq!(failure.publication, Publication::NotPublished);
    assert_eq!(failure.cleanup, Cleanup::TemporaryRetained);
    assert_eq!(fixture.bytes("record"), b"previous");
    assert_eq!(fixture.bytes("unrelated"), b"outside retained");
    assert_eq!(temp_count(&fixture.path), 1);
}

#[test]
fn pre_publication_cleanup_directory_sync_failure_does_not_claim_durable_removal() {
    let fixture = Fixture::new();
    let root = fixture.root();
    root.write(Path::new("record"), b"previous", 4096).unwrap();
    let faults = Faults {
        file_sync: true,
        directory_sync_failure: Some(1),
        ..Default::default()
    };
    let failure = root
        .write_inner(Path::new("record"), b"new", 4096, Some(4096), &faults)
        .unwrap_err();
    assert_eq!(failure.publication, Publication::NotPublished);
    assert_eq!(failure.cleanup, Cleanup::RemovalDurabilityUnknown);
    assert_eq!(fixture.bytes("record"), b"previous");
    assert_eq!(
        temp_count(&fixture.path),
        0,
        "removed now, not necessarily after power loss"
    );
    assert!(failure
        .to_string()
        .contains("Temporary settings files may remain. Restart the app and try again."));
}

#[test]
fn save_failure_messages_offer_available_recovery_without_internal_instructions() {
    for publication in [
        Publication::NotPublished,
        Publication::PublishedDurabilityUnknown,
    ] {
        let failure = WriteFailure {
            cause: RecordError::Changed,
            publication,
            cleanup: Cleanup::TemporaryRetained,
        };
        let message = failure.to_string();
        assert!(message.contains("Reload"));
        assert!(message.contains("Restart the app and try again."));
        assert!(!message.contains("publication"));
        assert!(!message.contains("power-loss"));
        assert!(!message.contains("dispatch"));
    }
}

struct ReboundCleanup {
    app: PathBuf,
    held: PathBuf,
}
impl Operations for ReboundCleanup {
    fn sync_file(&self, _: &File) -> Result<(), RecordError> {
        fs::rename(&self.app, &self.held).unwrap();
        DirBuilder::new().mode(0o700).create(&self.app).unwrap();
        private_file(
            &self.app.join("outside"),
            b"replacement root must be preserved",
        );
        Err(RecordError::Io(std::io::ErrorKind::Other))
    }
    fn rename(
        &self,
        directory: &directory::Directory,
        temporary: &OsStr,
        destination: &OsStr,
    ) -> Result<(), RecordError> {
        System.rename(directory, temporary, destination)
    }
    fn sync_directory(&self, directory: &directory::Directory) -> Result<(), RecordError> {
        System.sync_directory(directory)
    }
    fn unlink(
        &self,
        directory: &directory::Directory,
        temporary: &OsStr,
    ) -> Result<(), RecordError> {
        System.unlink(directory, temporary)
    }
}

#[test]
fn failed_write_cleanup_uses_only_held_directory_after_root_rename_and_rebind() {
    let fixture = Fixture::new();
    let app = fixture.path.join("app");
    DirBuilder::new().mode(0o700).create(&app).unwrap();
    let root = Root::capture(&app).unwrap();
    root.write(Path::new("record"), b"previous", 4096).unwrap();
    let held = fixture.path.join("held-app");
    let failure = root
        .write_inner(
            Path::new("record"),
            b"new",
            4096,
            Some(4096),
            &ReboundCleanup {
                app: app.clone(),
                held: held.clone(),
            },
        )
        .unwrap_err();
    assert_eq!(failure.publication, Publication::NotPublished);
    assert_eq!(failure.cleanup, Cleanup::Removed);
    assert_eq!(fs::read(held.join("record")).unwrap(), b"previous");
    assert_eq!(temp_count(&held), 0);
    assert_eq!(
        fs::read(app.join("outside")).unwrap(),
        b"replacement root must be preserved"
    );
    assert_eq!(temp_count(&app), 0);
}

struct ReplacedTemp {
    app: PathBuf,
}
impl Operations for ReplacedTemp {
    fn sync_file(&self, _: &File) -> Result<(), RecordError> {
        let temp = fs::read_dir(&self.app)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(".device-record-")
            })
            .unwrap();
        fs::rename(&temp, self.app.join("original-held-temp")).unwrap();
        private_file(&temp, b"unrelated replacement temp name");
        Err(RecordError::Io(std::io::ErrorKind::Other))
    }
    fn rename(
        &self,
        directory: &directory::Directory,
        temporary: &OsStr,
        destination: &OsStr,
    ) -> Result<(), RecordError> {
        System.rename(directory, temporary, destination)
    }
    fn sync_directory(&self, directory: &directory::Directory) -> Result<(), RecordError> {
        System.sync_directory(directory)
    }
    fn unlink(
        &self,
        directory: &directory::Directory,
        temporary: &OsStr,
    ) -> Result<(), RecordError> {
        System.unlink(directory, temporary)
    }
}

#[test]
fn cleanup_never_deletes_a_temp_name_replaced_with_another_inode() {
    let fixture = Fixture::new();
    let root = fixture.root();
    root.write(Path::new("record"), b"previous", 4096).unwrap();
    let failure = root
        .write_inner(
            Path::new("record"),
            b"new",
            4096,
            Some(4096),
            &ReplacedTemp {
                app: fixture.path.clone(),
            },
        )
        .unwrap_err();
    assert_eq!(failure.publication, Publication::NotPublished);
    assert_eq!(failure.cleanup, Cleanup::TemporaryRetained);
    assert_eq!(fixture.bytes("record"), b"previous");
    assert_eq!(fixture.bytes("original-held-temp"), b"new");
    let substituted = fs::read_dir(&fixture.path)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(".device-record-")
        })
        .unwrap();
    assert_eq!(
        fs::read(substituted).unwrap(),
        b"unrelated replacement temp name"
    );
}

#[test]
fn uncertain_reconciliation_refuses_equal_bytes_on_a_replacement_inode() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let faults = Faults {
        directory_sync_failure: Some(1),
        ..Default::default()
    };
    assert_eq!(
        root.write_inner(Path::new("record"), b"intended", 4096, Some(4096), &faults)
            .unwrap_err()
            .publication,
        Publication::PublishedDurabilityUnknown
    );
    fs::rename(
        fixture.path.join("record"),
        fixture.path.join("original-published"),
    )
    .unwrap();
    private_file(&fixture.path.join("record"), b"intended");
    let failure = root
        .reconcile(Path::new("record"), b"intended", 4096)
        .unwrap_err();
    assert_eq!(failure.publication, Publication::PublishedDurabilityUnknown);
    assert_eq!(failure.cause, RecordError::Changed);
    assert_eq!(fixture.bytes("record"), b"intended");
    assert_eq!(fixture.bytes("original-published"), b"intended");
    assert!(root.write(Path::new("record"), b"new", 4096).is_err());
}

#[test]
#[ignore = "requires root in a disposable fixture to create foreign ownership; run separately"]
fn actual_foreign_owned_ancestor_and_destination_are_refused_without_chown_or_byte_loss() {
    assert_eq!(
        rustix::process::geteuid().as_raw(),
        0,
        "privileged disposable fixture only"
    );
    let fixture = Fixture::new();
    let root = fixture.root();
    let foreign = fixture.path.join("foreign");
    DirBuilder::new().mode(0o700).create(&foreign).unwrap();
    private_file(&foreign.join("record"), b"foreign original bytes");
    std::os::unix::fs::chown(&foreign, Some(65534), None).unwrap();
    assert!(matches!(
        Root::capture(&foreign),
        Err(RecordError::ForeignOwner)
    ));
    assert!(matches!(
        Root::capture(&foreign.join("app")),
        Err(RecordError::ForeignOwner)
    ));
    assert!(root.read(Path::new("foreign/record"), 4096).is_err());
    assert!(root
        .write(Path::new("foreign/record"), b"new", 4096)
        .is_err());
    assert_eq!(fs::metadata(&foreign).unwrap().uid(), 65534);
    assert_eq!(
        fs::read(foreign.join("record")).unwrap(),
        b"foreign original bytes"
    );
    private_file(&fixture.path.join("foreign-file"), b"foreign file original");
    std::os::unix::fs::chown(fixture.path.join("foreign-file"), Some(65534), None).unwrap();
    assert_eq!(
        root.read(Path::new("foreign-file"), 4096).unwrap_err(),
        RecordError::ForeignOwner
    );
    assert!(root.write(Path::new("foreign-file"), b"new", 4096).is_err());
    assert_eq!(fixture.bytes("foreign-file"), b"foreign file original");
    assert_eq!(
        fs::metadata(fixture.path.join("foreign-file"))
            .unwrap()
            .uid(),
        65534
    );
}
