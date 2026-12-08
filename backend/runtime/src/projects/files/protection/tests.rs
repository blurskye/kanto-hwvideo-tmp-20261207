use super::*;
use crate::{projects::Directory, resources::RuntimeResources};
use sha2::Digest;
mod descriptor;
struct Fixture(std::path::PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "kanto-sealed-protection-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn directory(&self, name: &str) -> Directory {
        let path = self.0.join(name);
        let path = path.to_str().unwrap();
        let (d, i) = Directory::identity(path).unwrap();
        Directory::open(path, &d, &i).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
#[test]
fn physical_canonical_custody_blob_and_history_roots_and_ancestors_never_acquire_file_grants() {
    let f = Fixture::new();
    for root in [
        "canonical",
        "custody",
        "blobs",
        "private-history",
        "project",
    ] {
        std::fs::create_dir(f.0.join(root)).unwrap();
    }
    let roots = ["canonical", "custody", "blobs", "private-history"].map(|p| f.0.join(p));
    let guard = ProtectedFiles::from_roots(&roots).unwrap();
    for p in ["canonical", "custody", "blobs", "private-history", ""] {
        assert!(
            guard
                .validate_project(&f.directory(p).protection_root().unwrap())
                .is_err(),
            "{p}"
        );
    }
    std::fs::write(f.0.join("project/text"), "保持\r\n👩‍💻\n").unwrap();
    let directory = f.directory("project");
    guard
        .validate_project(&directory.protection_root().unwrap())
        .unwrap();
    assert_eq!(
        directory.read("text").unwrap().as_bytes(),
        "保持\r\n👩‍💻\n".as_bytes()
    );
}
#[tokio::test]
async fn protecting_the_blob_store_refuses_a_project_that_contains_it() {
    use crate::attachments::blob_store::BlobStore;
    let f = Fixture::new();
    let mut resources = RuntimeResources::open(&f.0.join("installation"))
        .await
        .unwrap();
    std::fs::create_dir(f.0.join("project")).unwrap();
    resources.handles =
        crate::resources::RuntimeHandles::new(BlobStore::new(f.0.join("project/blobs")).unwrap());
    let bytes = b"canonical attachment".to_vec();
    let hash = data_encoding::HEXLOWER.encode(&sha2::Sha256::digest(&bytes));
    let fixture_path = f.0.join("attachment.zst");
    let mut compressed = std::fs::File::create(&fixture_path).unwrap();
    zstd::stream::copy_encode(bytes.as_slice(), &mut compressed, 3).unwrap();
    drop(compressed);
    let location = resources
        .handles
        .blobs
        .put_file(&hash, std::fs::File::open(fixture_path).unwrap())
        .await
        .unwrap();
    // The daemon passes the blob store root with the other private roots.
    let guard = ProtectedFiles::capture(&[resources.handles.blobs.root().to_owned()]).unwrap();
    assert!(guard
        .validate_project(&f.directory("project").protection_root().unwrap())
        .is_err());
    assert!(f.directory("project").with_protection(guard).is_err());
    assert_eq!(
        zstd::stream::decode_all(
            std::fs::File::open(resources.handles.blobs.root().join(location.object_key)).unwrap()
        )
        .unwrap(),
        bytes
    );
}

#[test]
fn hardlinked_private_file_is_denied_without_reading_or_modifying_its_content() {
    let f = Fixture::new();
    std::fs::create_dir(f.0.join("private")).unwrap();
    std::fs::create_dir(f.0.join("project")).unwrap();
    let bytes = "private 日本\r\n👩‍💻\n";
    std::fs::write(f.0.join("private/secret"), bytes).unwrap();
    std::fs::hard_link(f.0.join("private/secret"), f.0.join("project/innocent")).unwrap();
    let guard = ProtectedFiles::from_roots(&[f.0.join("private")]).unwrap();
    assert!(guard
        .validate_project(&f.directory("project").protection_root().unwrap())
        .is_err());
    let file = File::open(f.0.join("project/innocent")).unwrap();
    assert!(guard.check_regular_file(&file).is_err());
    assert_eq!(
        std::fs::read(f.0.join("private/secret")).unwrap(),
        bytes.as_bytes()
    );
}
#[test]
fn retained_private_directory_remains_excluded_after_rename_and_project_alias() {
    let f = Fixture::new();
    std::fs::create_dir(f.0.join("private")).unwrap();
    std::fs::create_dir(f.0.join("project")).unwrap();
    let guard = ProtectedFiles::from_roots(&[f.0.join("private")]).unwrap();
    let retained = Directory::root(f.0.join("private")).unwrap();
    std::fs::rename(f.0.join("private"), f.0.join("project/renamed-private")).unwrap();
    assert!(guard.check_directory(&retained).is_err());
    assert!(guard
        .validate_project(&f.directory("project").protection_root().unwrap())
        .is_err());
    assert!(guard
        .validate_project(
            &f.directory("project/renamed-private")
                .protection_root()
                .unwrap()
        )
        .is_err());
}
#[test]
fn captured_private_inode_is_still_denied_after_file_rename_out_of_private_namespace() {
    let f = Fixture::new();
    std::fs::create_dir(f.0.join("private")).unwrap();
    std::fs::create_dir(f.0.join("project")).unwrap();
    std::fs::write(f.0.join("private/record"), "exact private\r\n保持\n").unwrap();
    let guard = ProtectedFiles::from_roots(&[f.0.join("private")]).unwrap();
    std::fs::rename(f.0.join("private/record"), f.0.join("project/alias")).unwrap();
    let file = File::open(f.0.join("project/alias")).unwrap();
    assert_eq!(file.metadata().unwrap().nlink(), 1);
    assert!(guard.check_regular_file(&file).is_err());
    assert!(guard
        .validate_project(&f.directory("project").protection_root().unwrap())
        .is_err());
}
#[test]
fn sealing_one_recorded_copy_still_excludes_other_runtime_files() {
    let f = Fixture::new();
    let copy = "bots/one/projects/shared";
    let other = "bots/two/projects/shared";
    for dir in [copy, other, "custody"] {
        std::fs::create_dir_all(f.0.join(dir)).unwrap();
    }
    std::fs::write(f.0.join(copy).join("allowed"), "copied text").unwrap();
    for private in ["custody/value", "bots/two/projects/shared/value"] {
        std::fs::write(f.0.join(private), "private text").unwrap();
    }
    let protection =
        ProtectedFiles::capture_with_bot_projects(std::slice::from_ref(&f.0), &f.0).unwrap();
    assert!(f
        .directory(copy)
        .with_protection(protection.clone())
        .is_err());

    let pinned_root =
        ProtectedFiles::capture_with_bot_projects(&[f.0.clone(), f.0.join(copy)], &f.0).unwrap();
    let directory = f.directory(copy);
    let scoped = pinned_root
        .for_bot_copy(&f.0.join(copy), &directory)
        .unwrap();
    assert!(directory.with_protection(scoped).is_err());

    let directory = f.directory(copy);
    let scoped = protection
        .for_bot_copy(&f.0.join(copy), &directory)
        .unwrap();
    assert!(f.directory(other).with_protection(scoped.clone()).is_err());
    let guarded = directory.with_protection(scoped).unwrap();
    assert_eq!(guarded.read("allowed").unwrap(), "copied text");

    for (index, private) in ["custody/value", "bots/two/projects/shared/value"]
        .into_iter()
        .enumerate()
    {
        let alias = format!("moved-{index}");
        std::fs::rename(f.0.join(private), f.0.join(copy).join(&alias)).unwrap();
        assert!(guarded.read(&alias).is_err(), "{private} must stay private");
    }
    std::fs::rename(f.0.join(copy), f.0.join("relocated")).unwrap();
    assert!(guarded.read("allowed").is_err());
}

#[test]
fn private_inventory_limits_do_not_block_runtime_protection_capture() {
    let f = Fixture::new();
    std::fs::create_dir(f.0.join("private")).unwrap();
    std::fs::create_dir(f.0.join("project")).unwrap();
    let mut deep = f.0.join("private");
    for _ in 0..65 {
        deep.push("nested");
        std::fs::create_dir(&deep).unwrap();
    }
    let guard = ProtectedFiles::capture(&[f.0.join("private")]).unwrap();
    // Only delegated operations need the complete inventory; ordinary startup
    // and chats can proceed even when that inventory exceeds its bound.
    assert!(guard
        .validate_project(&f.directory("project").protection_root().unwrap())
        .is_err());
}

#[test]
fn symlink_root_and_unknown_protection_are_not_sandbox_evidence() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    std::fs::create_dir(f.0.join("private")).unwrap();
    symlink(f.0.join("private"), f.0.join("alias")).unwrap();
    assert!(ProtectedFiles::from_roots(&[f.0.join("alias")]).is_err());
    assert!(ProtectedFiles::from_roots(&[]).is_err());
}
