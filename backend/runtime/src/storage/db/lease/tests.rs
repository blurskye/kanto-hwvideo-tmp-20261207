use super::*;

fn temporary_root(tag: &str) -> PathBuf {
    let root =
        std::env::temp_dir().join(format!("kanto-lease-{tag}-{:032x}", rand::random::<u128>()));
    std::fs::create_dir_all(&root).unwrap();
    root
}

/// One real file has exactly one lease across plain, `..` and symlinked
/// directory spellings; dropping the real owner releases it.
#[test]
fn one_real_file_has_one_lease_across_spellings() {
    let root = temporary_root("file-alias");
    let file = root.join("bootstrap.json");
    let first = FileLease::try_acquire(&file).unwrap();
    assert!(FileLease::try_acquire(&file).is_err());
    let dotted = root
        .join("..")
        .join(root.file_name().unwrap())
        .join("bootstrap.json");
    assert!(FileLease::try_acquire(&dotted).is_err());
    assert!(first.covers(&dotted));
    drop(first);
    let second = FileLease::try_acquire(&dotted).unwrap();
    assert!(second.covers(&file));
    drop(second);
    std::fs::remove_dir_all(root).unwrap();
}

/// The lock is per open file, not per lexical path: a different real file
/// in the same directory stays free.
#[test]
fn sibling_files_do_not_share_a_lease() {
    let root = temporary_root("file-sibling");
    let first = FileLease::try_acquire(&root.join("bootstrap.json")).unwrap();
    let second = FileLease::try_acquire(&root.join("other.json")).unwrap();
    assert!(!first.covers(&root.join("other.json")));
    drop(first);
    drop(second);
    std::fs::remove_dir_all(root).unwrap();
}

/// A SQLite URL leases the real file behind every spelling, so two
/// configuration roots selecting it cannot both start; different files
/// compose independently.
#[tokio::test]
async fn sqlite_store_lease_is_per_physical_file() {
    let root = temporary_root("store-sqlite");
    let file = root.join("kanto.sqlite3");
    let url = format!("sqlite://{}", file.display());
    let alias_url = format!(
        "sqlite://{}?mode=rwc",
        root.join("..")
            .join(root.file_name().unwrap())
            .join("kanto.sqlite3")
            .display()
    );
    let first = StoreLease::try_acquire(&url).await.unwrap();
    assert!(StoreLease::try_acquire(&url).await.is_err());
    assert!(StoreLease::try_acquire(&alias_url).await.is_err());
    let other = root.join("other.sqlite3");
    let second = StoreLease::try_acquire(&format!("sqlite://{}", other.display()))
        .await
        .unwrap();
    assert!(!first.covers_sqlite_file(&other));
    assert!(first.covers_sqlite_file(&file));
    drop(first);
    let third = StoreLease::try_acquire(&alias_url).await.unwrap();
    assert!(third.covers_sqlite_file(&file));
    drop(second);
    drop(third);
    std::fs::remove_dir_all(root).unwrap();
}

/// A file symlink spelling resolves to the real file's companion, so the
/// alias can never take a second lease on the same real database.
#[cfg(unix)]
#[test]
fn file_symlink_leases_the_real_file() {
    let real_root = temporary_root("file-link-real");
    let alias_root = temporary_root("file-link-alias");
    let real = real_root.join("kanto.sqlite3");
    std::fs::write(&real, b"existing").unwrap();
    let alias = alias_root.join("alias.sqlite3");
    std::os::unix::fs::symlink(&real, &alias).unwrap();

    let first = FileLease::try_acquire(&alias).unwrap();
    assert!(
        first.covers(&real),
        "the alias must lease the real file's companion"
    );
    assert!(FileLease::try_acquire(&real).is_err());
    assert!(
        real_root.join(".kanto.sqlite3.kanto.lock").exists(),
        "the companion must live beside the real file, not the alias"
    );
    assert!(!alias_root.join(".alias.sqlite3.kanto.lock").exists());
    drop(first);
    let second = FileLease::try_acquire(&real).unwrap();
    assert!(second.covers(&alias));
    drop(second);
    std::fs::remove_dir_all(real_root).unwrap();
    std::fs::remove_dir_all(alias_root).unwrap();
}

/// A supported alias may name a real file under a directory that does not
/// exist yet: the pure resolver creates nothing, and the effectful lease
/// creates the real parent owner-private before opening its companion.
#[cfg(unix)]
#[test]
fn file_symlink_lease_creates_the_missing_real_parent() {
    let root = temporary_root("file-link-missing-parent");
    let alias = root.join("alias.sqlite3");
    let real_parent = root.join("real/missing");
    let real = real_parent.join("db.sqlite3");
    std::os::unix::fs::symlink(&real, &alias).unwrap();

    assert_eq!(
        resolve_physical_file(&alias).unwrap(),
        std::fs::canonicalize(&root)
            .unwrap()
            .join("real/missing/db.sqlite3")
    );
    assert!(
        !real_parent.exists(),
        "the pure resolver must not create the real parent"
    );

    let first = FileLease::try_acquire(&alias).unwrap();
    assert!(first.covers(&real));
    assert!(
        real_parent.join(".db.sqlite3.kanto.lock").exists(),
        "the companion must live beside the resolved real file"
    );
    assert!(FileLease::try_acquire(&real).is_err());
    drop(first);
    let second = FileLease::try_acquire(&real).unwrap();
    assert!(second.covers(&alias));
    drop(second);
    std::fs::remove_dir_all(root).unwrap();
}

/// Physical resolution follows a dangling file symlink to its named
/// target (existing parent or not) and refuses a symlink cycle with a
/// clear error instead of falling back to a lexical path. It never
/// creates, locks or writes anything.
#[cfg(unix)]
#[test]
fn physical_file_resolution_follows_dangling_links_and_refuses_cycles() {
    let root = temporary_root("physical-resolution");
    let real_dir = root.join("real");
    std::fs::create_dir_all(&real_dir).unwrap();
    let dangling = root.join("alias.sqlite3");
    std::os::unix::fs::symlink(real_dir.join("missing.sqlite3"), &dangling).unwrap();

    assert_eq!(
        resolve_physical_file(&dangling).unwrap(),
        std::fs::canonicalize(&real_dir)
            .unwrap()
            .join("missing.sqlite3")
    );
    assert!(!dangling.exists());
    assert!(!real_dir.join("missing.sqlite3").exists());

    // A missing target directory stays lexical under its deepest existing
    // ancestor: nothing exists there to resolve yet.
    let missing_dir_target = root.join("missing").join("future.sqlite3");
    assert_eq!(
        resolve_physical_file(&missing_dir_target).unwrap(),
        std::fs::canonicalize(&root)
            .unwrap()
            .join("missing/future.sqlite3")
    );
    assert!(!root.join("missing").exists());

    let first = root.join("cycle-a");
    let second = root.join("cycle-b");
    std::os::unix::fs::symlink(&second, &first).unwrap();
    std::os::unix::fs::symlink(&first, &second).unwrap();
    let error = resolve_physical_file(&first).unwrap_err();
    assert!(
        format!("{error:#}").contains("resolve"),
        "a symlink cycle must be a clear resolution error: {error:#}"
    );
    let _ = std::fs::remove_dir_all(root);
}

/// A percent-escaped SQLite URL leases the file the driver actually opens,
/// and `mode=memory` is never treated as a file (even with a path in it).
#[tokio::test]
async fn percent_escaped_urls_and_memory_modes_follow_driver_semantics() {
    let root = temporary_root("percent-url");
    let file = root.join("lim it.sqlite3");
    let encoded_url = format!("sqlite://{}/lim%20it.sqlite3?mode=rwc", root.display());
    let plain_url = format!("sqlite://{}?mode=rwc", file.display());
    let first = StoreLease::try_acquire(&encoded_url).await.unwrap();
    assert!(first.covers_sqlite_file(&file));
    assert!(
        StoreLease::try_acquire(&plain_url).await.is_err(),
        "the plain spelling must conflict with the percent-escaped spelling"
    );
    drop(first);
    let second = StoreLease::try_acquire(&plain_url).await.unwrap();
    assert!(second.covers_sqlite_file(&file));
    drop(second);

    for url in [
        "sqlite::memory:".to_owned(),
        "sqlite://:memory:".to_owned(),
        "sqlite://?mode=memory".to_owned(),
        "sqlite://sqlite::memory:".to_owned(),
        "sqlite:sqlite::memory:".to_owned(),
        format!("sqlite://{}/memory.sqlite3?mode=memory", root.display()),
    ] {
        assert!(
            matches!(
                StoreLease::try_acquire(&url).await.unwrap(),
                StoreLease::Unleased
            ),
            "{url} must not lease a file"
        );
    }
    assert!(!root.join(".memory.sqlite3.kanto.lock").exists());
    std::fs::remove_dir_all(root).unwrap();
}

/// The driver's repeated-prefix memory aliases resolve to an in-memory
/// database rather than a private generated filename, while valid file
/// spellings keep their percent-decoded identity even when the name
/// contains a colon or space that the driver's URL round-trip cannot spell
/// back.
#[test]
fn driver_memory_aliases_and_odd_file_names_resolve_consistently() {
    for url in [
        "sqlite://sqlite::memory:",
        "sqlite:sqlite::memory:",
        "sqlite://sqlite:sqlite::memory:",
    ] {
        assert_eq!(sqlite_file_from_url(url), None, "{url} must be in-memory");
    }
    for (url, expected) in [
        (
            "sqlite://data:colon.sqlite3",
            PathBuf::from("data:colon.sqlite3"),
        ),
        (
            "sqlite://data%3Acolon.sqlite3",
            PathBuf::from("data:colon.sqlite3"),
        ),
        ("sqlite://lim%20it.sqlite3", PathBuf::from("lim it.sqlite3")),
        (
            "sqlite:///tmp/lim%20it.sqlite3?mode=rwc",
            PathBuf::from("/tmp/lim it.sqlite3"),
        ),
    ] {
        assert_eq!(
            sqlite_file_from_url(url).as_deref(),
            Some(expected.as_path()),
            "{url} must resolve to its real decoded file"
        );
    }
    assert_eq!(sqlite_file_from_url("postgres://user@host/db"), None);
}

/// A pre-existing symlink or hardlink at the companion path cannot redirect
/// the lock or the owner-private permission change to another file.
#[cfg(unix)]
#[test]
fn lock_companion_symlink_or_hardlink_is_refused() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = temporary_root("lock-redirect");
    let victim = root.join("victim");
    std::fs::write(&victim, b"not a lock").unwrap();
    std::fs::set_permissions(&victim, std::fs::Permissions::from_mode(0o644)).unwrap();
    let target = root.join("kanto.sqlite3");
    let companion = root.join(".kanto.sqlite3.kanto.lock");

    std::os::unix::fs::symlink(&victim, &companion).unwrap();
    assert!(FileLease::try_acquire(&target).is_err());
    std::fs::remove_file(&companion).unwrap();

    std::fs::hard_link(&victim, &companion).unwrap();
    assert!(FileLease::try_acquire(&target).is_err());
    std::fs::remove_file(&companion).unwrap();

    assert_eq!(std::fs::read(&victim).unwrap(), b"not a lock");
    assert_eq!(
        std::fs::metadata(&victim).unwrap().permissions().mode() & 0o777,
        0o644
    );
    std::fs::remove_dir_all(root).unwrap();
}

/// A target that is hardlinked under a second name has two companion lock
/// names for the same bytes; each lease would look exclusive. Refuse the
/// hardlinked target before any companion is created.
#[cfg(unix)]
#[test]
fn hardlinked_targets_are_refused_before_any_companion_lock_exists() {
    let root = temporary_root("target-hardlink");
    let target = root.join("kanto.sqlite3");
    std::fs::write(&target, b"existing").unwrap();
    let alias = root.join("alias.sqlite3");
    std::fs::hard_link(&target, &alias).unwrap();

    for name in [&target, &alias] {
        let error = FileLease::try_acquire(name).unwrap_err();
        let text = format!("{error:#}");
        assert!(text.contains("hardlinked"), "{name:?}: {text}");
    }
    assert!(!root.join(".kanto.sqlite3.kanto.lock").exists());
    assert!(!root.join(".alias.sqlite3.kanto.lock").exists());
    assert_eq!(std::fs::read(&target).unwrap(), b"existing");
    std::fs::remove_dir_all(root).unwrap();
}

/// The database lease path refuses both hardlinked names of one physical
/// database instead of treating two lock companions as two resources.
#[cfg(unix)]
#[tokio::test]
async fn hardlinked_database_targets_cannot_take_two_leases() {
    let root = temporary_root("store-hardlink");
    let target = root.join("kanto.sqlite3");
    std::fs::write(&target, b"existing").unwrap();
    let alias = root.join("alias.sqlite3");
    std::fs::hard_link(&target, &alias).unwrap();
    let target_url = format!("sqlite://{}", target.display());
    let alias_url = format!("sqlite://{}", alias.display());

    assert!(StoreLease::try_acquire(&target_url).await.is_err());
    assert!(StoreLease::try_acquire(&alias_url).await.is_err());
    assert!(!root.join(".kanto.sqlite3.kanto.lock").exists());
    assert!(!root.join(".alias.sqlite3.kanto.lock").exists());
    std::fs::remove_dir_all(root).unwrap();
}

/// External or malformed spellings fail with the actionable unsupported
/// error, never echo a credential-bearing URL, and an upper-case or
/// whitespace-padded PostgreSQL spelling cannot slip past the guard.
#[test]
fn external_storage_errors_are_actionable_and_never_leak_credentials() {
    let secret = "postgres://owner:supersecret@example/db";
    for url in [
        secret,
        "PostgreSQL://owner:supersecret@example/db",
        "  postgres://owner:supersecret@example/db  ",
        "mysql://owner:supersecret@example/db",
        "https://example/db",
        "file:///tmp/kanto.sqlite3",
        "/tmp/plain.sqlite3",
        ":memory:",
        ":memory:?cache=shared",
    ] {
        let error = reject_external_storage_url(url).unwrap_err();
        let text = format!("{error:#}");
        assert!(
            text.contains("UNSUPPORTED_EXTERNAL_STORAGE"),
            "{url:?} must fail with the actionable error: {text}"
        );
        assert!(
            !text.contains("supersecret") && !text.contains("postgres://"),
            "the refusal must not echo the connection string: {text}"
        );
        assert!(
            !text.contains("previous Kanto checkpoint"),
            "the refusal must not advertise a nonexistent Kanto export command: {text}"
        );
    }
    for url in [
        "sqlite::memory:",
        "sqlite:///tmp/kanto.sqlite3",
        "  sqlite:///tmp/x  ",
    ] {
        assert!(
            reject_external_storage_url(url).is_ok(),
            "{url} must be admitted as a SQLite spelling"
        );
    }
    // A differently-cased scheme is never a URL the driver recognizes, so
    // it must not create an ad-hoc file instead of failing closed.
    for url in ["SQLITE:///tmp/x", "  Sqlite:///tmp/x  "] {
        assert!(reject_external_storage_url(url).is_err(), "{url}");
    }
}

/// Case and whitespace never change which real file a SQLite URL names, so
/// an upper-case spelling cannot take a second unleased connection to the
/// same database and memory spellings stay memory.
#[test]
fn sqlite_spelling_is_case_and_whitespace_tolerant() {
    assert_eq!(
        sqlite_file_from_url("  sqlite:///tmp/kanto.sqlite3  ").as_deref(),
        Some(Path::new("/tmp/kanto.sqlite3"))
    );
    assert_eq!(sqlite_file_from_url("  sqlite::memory:  "), None);
    assert_eq!(sqlite_file_from_url("  SQLITE:///tmp/x  "), None);
    assert_eq!(sqlite_file_from_url("MEMORY://x"), None);
    let error = reject_external_storage_url(" PostgreSQL://host/db ").unwrap_err();
    assert!(error.to_string().contains("configured for PostgreSQL"));
}

/// SQLx keeps a leading `file:` in the filename it hands to SQLite with
/// `SQLITE_OPEN_URI`, where SQLite strips the scheme and opens the named
/// URI target. The pure physical map would instead treat it as a literal
/// cwd-relative name, so the canonical resolver refuses the spelling
/// before a lease, directory or companion lock can be created, while a
/// literal colon that SQLite keeps is still a normal file.
#[test]
fn nested_file_uri_filenames_are_refused_by_the_canonical_resolver() {
    let target = PathBuf::from("/tmp/kanto-nested-file-uri/db.sqlite3");
    let url = format!("sqlite://file:{}", target.display());
    let parsed = sqlite_file_from_url(&url);
    assert_eq!(
        parsed,
        Some(PathBuf::from(format!("file:{}", target.display()))),
        "the driver parser keeps the nested file: spelling"
    );
    let error = canonical_sqlite_file_from_url(&url).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("file:"), "{text}");
    assert!(text.contains("untouched"), "{text}");

    // Repeated `sqlite://` prefixes cannot smuggle the same ambiguity.
    assert!(canonical_sqlite_file_from_url(&format!(
        "sqlite://sqlite://file:{}",
        target.display()
    ))
    .is_err());
    // A percent-encoded scheme is decoded by the driver before SQLite's
    // case-sensitive `file:` check, so it is the same refusal.
    assert!(canonical_sqlite_file_from_url("sqlite://file%3A/tmp/x.sqlite3").is_err());

    // SQLite compares the URI scheme case-sensitively; these stay literal
    // names and the odd colons are preserved.
    assert_eq!(
        canonical_sqlite_file_from_url("sqlite://FILE:current.sqlite3").unwrap(),
        Some(PathBuf::from("FILE:current.sqlite3"))
    );
    assert_eq!(
        canonical_sqlite_file_from_url("sqlite://data:colon.sqlite3").unwrap(),
        Some(PathBuf::from("data:colon.sqlite3"))
    );
    assert_eq!(
        canonical_sqlite_file_from_url("sqlite::memory:").unwrap(),
        None
    );
}

/// Taking a lease on a nested `file:` URL must refuse before the literal
/// cwd-relative parent directory (the wrong custody root) can be created.
#[cfg(unix)]
#[tokio::test]
async fn nested_file_uri_lease_refuses_before_creating_the_literal_path() {
    const CHILD: &str = "KANTO_TEST_NESTED_FILE_LEASE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let root = temporary_root("nested-file-lease");
        let (_, module) = module_path!().split_once("::").unwrap();
        let name =
            format!("{module}::nested_file_uri_lease_refuses_before_creating_the_literal_path");
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .current_dir(&root)
            .env(CHILD, "1")
            .arg("--exact")
            .arg(name)
            .output();
        let ran = root.join("checked").is_file();
        std::fs::remove_dir_all(root).unwrap();
        let output = output.unwrap();
        assert!(
            output.status.success() && ran,
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let root = std::env::current_dir().unwrap();
    let target = root.join("db.sqlite3");
    let url = format!("sqlite://file:{}", target.display());
    let error = StoreLease::try_acquire(&url)
        .await
        .err()
        .expect("a nested file: URI must be refused");
    let error = format!("{error:#}");
    assert!(error.contains("UNSUPPORTED_DATABASE_URL") && error.contains("file:"));
    assert!(!target.exists(), "the driver target must not be created");
    assert!(
        !root.join("file:").exists(),
        "the refusal must precede creating the literal file: directory"
    );
    assert!(!root.join(".db.sqlite3.kanto.lock").exists());
    std::fs::write(root.join("checked"), b"").unwrap();
}
