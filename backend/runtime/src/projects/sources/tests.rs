use super::*;

fn fixture() -> (crate::storage::db::test_support::TestDirectory, PathBuf) {
    let root = crate::storage::db::test_support::TestDirectory::new();
    let home = std::fs::canonicalize(&*root).unwrap();
    for folder in ["b-notes", "A-repo/.git", ".hidden", "deep/inner"] {
        std::fs::create_dir_all(home.join(folder)).unwrap();
    }
    std::fs::write(home.join("file.txt"), "never read").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("/", home.join("link-out")).unwrap();
    (root, home)
}

#[test]
fn listings_show_only_real_visible_folders_under_home() {
    let (_root, home) = fixture();
    let listing = list_folders(&home, None).unwrap();
    assert_eq!(listing.path, home.to_str().unwrap());
    assert_eq!(listing.parent, None);
    assert!(!listing.truncated);
    assert_eq!(
        listing
            .folders
            .iter()
            .map(|folder| (folder.name.as_str(), folder.git))
            .collect::<Vec<_>>(),
        [("A-repo", true), ("b-notes", false), ("deep", false)]
    );
    let deep = list_folders(&home, Some(home.join("deep").to_str().unwrap())).unwrap();
    assert_eq!(deep.parent.as_deref(), home.to_str());
    assert_eq!(deep.folders[0].name, "inner");
    for outside in [
        "/".to_owned(),
        home.join("deep/../..").to_str().unwrap().to_owned(),
        home.join("link-out").to_str().unwrap().to_owned(),
        home.join("file.txt").to_str().unwrap().to_owned(),
        home.join("missing").to_str().unwrap().to_owned(),
        "relative".to_owned(),
    ] {
        assert!(list_folders(&home, Some(&outside)).is_err(), "{outside}");
    }
}

#[test]
fn clone_targets_are_new_named_folders_under_home() {
    let (_root, home) = fixture();
    let request = |url: &str, parent: &Path, name: Option<&str>| CloneProject {
        url: url.into(),
        parent: parent.to_str().unwrap().into(),
        name: name.map(str::to_owned),
    };
    let (url, target) = clone_target(
        &home,
        &request(" https://github.com/me/tool.git ", &home, None),
    )
    .unwrap();
    assert_eq!(url, "https://github.com/me/tool.git");
    assert_eq!(target, home.join("tool"));
    assert_eq!(
        clone_target(
            &home,
            &request(
                "git@github.com:me/tool.git",
                &home.join("deep"),
                Some("mine")
            )
        )
        .unwrap()
        .1,
        home.join("deep/mine")
    );
    for (url, parent, name) in [
        ("file:///etc", home.clone(), None),
        ("ext::sh -c id", home.clone(), None),
        (
            "https://user:token@github.com/me/tool.git",
            home.clone(),
            None,
        ),
        (
            "https://github.com/me/tool.git",
            home.clone(),
            Some("A-repo"),
        ),
        (
            "https://github.com/me/tool.git",
            home.clone(),
            Some("../escape"),
        ),
        ("https://github.com/me/tool.git", home.clone(), Some(".git")),
        ("https://github.com/me/tool.git", PathBuf::from("/"), None),
    ] {
        assert!(
            clone_target(&home, &request(url, &parent, name)).is_err(),
            "{url} {name:?}"
        );
    }
}

#[tokio::test]
async fn a_new_folder_is_made_once_under_home_and_becomes_a_git_repository() {
    let (_root, home) = fixture();
    let request = |parent: &Path, name: &str| NewProjectFolder {
        parent: parent.to_str().unwrap().into(),
        name: name.into(),
    };
    let made = make_new_folder(&home, &request(&home.join("deep"), " fresh ")).unwrap();
    assert_eq!(made, home.join("deep/fresh"));
    assert!(made.is_dir());
    run_init(&made).await.unwrap();
    assert!(made.join(".git").is_dir());
    // Never into something that is already there, and never outside home.
    std::fs::write(home.join("taken.txt"), "kept").unwrap();
    for (parent, name) in [
        (home.join("deep"), "fresh"),
        (home.clone(), "A-repo"),
        (home.clone(), "taken.txt"),
        (home.clone(), "../escape"),
        (home.clone(), ".git"),
        (home.clone(), ""),
        (PathBuf::from("/"), "outside"),
        (home.join("link-out"), "outside"),
    ] {
        assert!(
            make_new_folder(&home, &request(&parent, name)).is_err(),
            "{parent:?} {name}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(home.join("taken.txt")).unwrap(),
        "kept"
    );
    assert!(std::fs::read_dir(home.join("deep/fresh/.git")).is_ok());
}

#[tokio::test]
async fn a_failed_clone_leaves_no_folder() {
    let (_root, home) = fixture();
    let target = home.join("refused");
    // Nothing listens on port 1, so git fails at once without the network.
    let failed = run_clone("https://127.0.0.1:1/me/tool.git", &target).await;
    assert!(failed.is_err());
    assert!(std::fs::symlink_metadata(&target).is_err());
}
