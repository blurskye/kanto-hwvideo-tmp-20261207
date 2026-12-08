use super::*;
use std::sync::Arc;

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let temp = std::env::temp_dir().canonicalize().unwrap();
        Self(temp.join(format!(
            "kanto-installation-{:032x}",
            rand::random::<u128>()
        )))
    }
    fn directory(&self) -> Directory {
        Directory::open(&self.0).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn concurrent_identity_creation_is_stable_and_preserves_existing_records() {
    let fixture = Fixture::new();
    let directory = Arc::new(fixture.directory());
    directory
        .write("native-session.json", b"existing protected session")
        .unwrap();
    let threads = (0..4)
        .map(|_| {
            let directory = Arc::clone(&directory);
            std::thread::spawn(move || directory.identity().unwrap())
        })
        .collect::<Vec<_>>();
    let ids = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect::<Vec<_>>();
    assert!(ids.iter().all(|id| id == &ids[0]));
    assert_eq!(fixture.directory().identity().unwrap(), ids[0]);
    assert_eq!(
        directory
            .read("native-session.json")
            .unwrap()
            .unwrap()
            .as_slice(),
        b"existing protected session"
    );
    assert_eq!(
        std::fs::metadata(fixture.0.join("installation-id"))
            .unwrap()
            .mode()
            & 0o777,
        0o600
    );
}

#[test]
fn invalid_identity_is_not_replaced_and_metadata_is_bounded() {
    let fixture = Fixture::new();
    let directory = fixture.directory();
    directory
        .write("installation-id", b"invalid existing identity")
        .unwrap();
    assert!(directory.identity().is_err());
    assert_eq!(
        directory
            .read("installation-id")
            .unwrap()
            .unwrap()
            .as_slice(),
        b"invalid existing identity"
    );
    assert!(directory
        .write("oversized", &vec![0; MAX_FILE + 1])
        .is_err());
    assert!(directory.read("oversized").unwrap().is_none());
    for name in ["", ".", "..", "../outside", "nested/file"] {
        assert!(directory.write(name, b"data").is_err());
    }
}

#[test]
fn symlinks_and_multiply_linked_records_are_rejected() {
    let fixture = Fixture::new();
    let directory = fixture.directory();
    directory.write("private", b"preserve").unwrap();
    std::os::unix::fs::symlink(fixture.0.join("private"), fixture.0.join("alias")).unwrap();
    assert!(directory.read("alias").is_err());
    std::fs::hard_link(fixture.0.join("private"), fixture.0.join("second-link")).unwrap();
    assert!(directory.read("private").is_err());
    assert!(directory.read("second-link").is_err());
    assert!(Directory::open(&fixture.0.join("alias/child")).is_err());
    assert!(Directory::open(&fixture.0.join("missing/../other")).is_err());
    assert!(!fixture.0.join("missing").exists());
    let child = fixture.0.join("child");
    Directory::open(&child).unwrap();
    assert!(Directory::open(&fixture.0.join("./child")).is_err());
    assert!(child.is_dir());
    assert_eq!(
        std::fs::read(fixture.0.join("private")).unwrap().as_slice(),
        b"preserve"
    );

    drop(directory.file("daemon.lock", true).unwrap());
    std::fs::hard_link(fixture.0.join("daemon.lock"), fixture.0.join("other")).unwrap();
    assert!(directory.file("daemon.lock", true).is_err());
    assert!(fixture.0.join("other").exists());
    std::fs::remove_file(fixture.0.join("other")).unwrap();
    std::fs::remove_file(fixture.0.join("daemon.lock")).unwrap();

    // Model a creator exiting after linkat but before removing the staging name.
    let staging = ".write-0123456789abcdef0123456789abcdef";
    let mut staged = File::from(
        openat(
            &directory.directory,
            staging,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL,
            Mode::from_raw_mode(0o600),
        )
        .unwrap(),
    );
    lock_exclusive(&staged).unwrap();
    stage(&mut staged, |_| Ok(())).unwrap();
    std::fs::hard_link(fixture.0.join(staging), fixture.0.join("daemon.lock")).unwrap();
    let inode = staged.metadata().unwrap().ino();
    drop(staged);

    let reopened = fixture.directory().file("daemon.lock", true).unwrap();
    assert_eq!(reopened.metadata().unwrap().ino(), inode);
    assert_eq!(reopened.metadata().unwrap().nlink(), 1);
    assert!(!fixture.0.join(staging).exists());
    crate::private_file::try_lock(&reopened).unwrap();
}

#[test]
fn pairing_first_root_is_protected_without_replacing_records() {
    let fixture = Fixture::new();
    let path = fixture.0.join("data");
    // A previous opener made the directories visible without syncing them.
    std::fs::create_dir_all(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let records = [
        ("client-secret", b"saved key".as_slice()),
        ("client-profiles.json", b"saved pairing".as_slice()),
    ];
    for (name, bytes) in records {
        std::fs::write(path.join(name), bytes).unwrap();
    }
    let directory = Directory::open(&path).unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o777, 0o700);
    let id = directory.identity().unwrap();
    assert_eq!(Directory::open(&path).unwrap().identity().unwrap(), id);
    for (name, bytes) in records {
        assert_eq!(std::fs::read(path.join(name)).unwrap(), bytes);
    }
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o777)).unwrap();
    assert!(Directory::open(&path).is_err());
}

#[test]
fn ancestors_must_be_owned_by_the_user_or_root_and_closed_to_others() {
    let folder = Path::new("/srv/kanto");
    assert!(check_ancestor(folder, 1000, 0o40755, 1000).is_ok());
    assert!(check_ancestor(folder, 0, 0o40755, 1000).is_ok());
    // Root's sticky /tmp is shared, but no one can replace our entries in it.
    assert!(check_ancestor(folder, 0, 0o41777, 1000).is_ok());
    assert!(check_ancestor(folder, 1001, 0o40755, 1000).is_err());
    assert!(check_ancestor(folder, 1000, 0o40775, 1000).is_err());
    assert!(check_ancestor(folder, 1000, 0o41777, 1000).is_err());
    assert!(check_ancestor(folder, 0, 0o40777, 1000).is_err());
}

#[test]
fn only_trusted_links_on_the_way_to_the_data_folder_are_resolved() {
    use std::os::unix::fs::{symlink, DirBuilderExt};
    let fixture = Fixture::new();
    let user = rustix::process::geteuid().as_raw();
    let base = &fixture.0;
    let folder = |path: &Path| {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
            .unwrap()
    };
    folder(&base.join("var/home"));
    folder(&base.join("other"));
    symlink("var/home", base.join("home")).unwrap();
    symlink(base.join("var"), base.join("absolute")).unwrap();
    symlink("../var/home", base.join("other/up")).unwrap();
    symlink("home", base.join("chain")).unwrap();
    symlink("loop", base.join("loop")).unwrap();

    // Relative, absolute, `..` and chained links resolve as the kernel does.
    let expected = base.join("var/home/user/kanto");
    for through in ["home", "absolute/home", "other/up", "chain"] {
        let path = base.join(through).join("user/kanto");
        assert_eq!(resolve_links_owned_by(&path, user, user).unwrap(), expected);
    }
    // The data folder itself is never resolved, so the walk refuses it.
    assert_eq!(
        resolve_links_owned_by(&base.join("home"), user, user).unwrap(),
        base.join("home")
    );
    assert!(resolve_links_owned_by(&base.join("loop/kanto"), user, user).is_err());
    // A link anyone but the trusted owner owns is refused.
    let other = if user == 0 { 1 } else { 0 };
    assert!(resolve_links_owned_by(&base.join("home/kanto"), other, user).is_err());
    if user != 0 {
        assert!(Directory::open(&base.join("home/kanto")).is_err());
        assert!(!base.join("var/home/kanto").exists());
    }
    // A folder others can change refuses the links inside it.
    std::fs::set_permissions(base.join("other"), std::fs::Permissions::from_mode(0o777)).unwrap();
    assert!(resolve_links_owned_by(&base.join("other/up/kanto"), user, user).is_err());
}
