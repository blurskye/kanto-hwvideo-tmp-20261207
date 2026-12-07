//! Bot copy changes with disposable git repositories: list, discard and merge.
use super::projects_tests::{grant, run_git, Fixture, OWNER};
use super::*;
use crate::identity::caller::{test_support::caller, AuthenticatedCaller};
use kanto_contracts::bots::{BotChange, BotChangeTarget, BotProjects};
use kanto_contracts::projects::ProjectDirectory;
use std::path::PathBuf;

struct Setup {
    fixture: Fixture,
    caller: AuthenticatedCaller,
    folder: PathBuf,
    project: ProjectDirectory,
    bot: Bot,
    copy: PathBuf,
}

impl Setup {
    /// A git project with one bot that works in a copy of it, made the way a run makes it.
    async fn new(name: &str, method: &str) -> Self {
        let fixture = Fixture::new().await;
        let folder = fixture.folder(name, method == "worktree");
        let project = fixture.register(&folder).await;
        let bot = fixture
            .save_bot(BotProjects::chosen(vec![grant(&project)]))
            .await;
        grants::start_directory(
            &fixture.database,
            &fixture.data_dir(),
            OWNER,
            &bot,
            &project.id,
        )
        .await
        .unwrap();
        let copy = grants::copy_path(&fixture.data_dir(), &bot.id, &project.id);
        let caller = caller(&fixture.resources, OWNER).await.unwrap();
        Self {
            fixture,
            caller,
            folder,
            project,
            bot,
            copy,
        }
    }

    fn target(&self) -> BotChangeTarget {
        BotChangeTarget {
            bot_id: self.bot.id.clone(),
            project_id: self.project.id.clone(),
        }
    }

    async fn changes(&self) -> Vec<BotChange> {
        changes::list(&self.fixture.database, &self.fixture.owner)
            .await
            .unwrap()
    }

    async fn discard(&self) -> anyhow::Result<()> {
        changes::discard(&self.caller, self.target(), None).await
    }

    async fn merge(&self) -> anyhow::Result<String> {
        changes::merge(&self.caller, self.target())
            .await
            .map(|outcome| outcome.into_message())
    }

    /// Two edited files, as a bot run leaves a copy.
    fn edit_two_files(&self) {
        std::fs::write(self.copy.join("README.md"), "hello\nworld\n").unwrap();
        std::fs::write(self.copy.join("src/main.rs"), "fn other() {}\n").unwrap();
    }
}

#[tokio::test]
async fn attention_tracks_owned_copy_revisions_until_dismissed_or_resolved() {
    use crate::attention::{dismiss, feed, Outside};
    use kanto_contracts::attention::AttentionKind;

    let setup = Setup::new("attention", "worktree").await;
    let db = &setup.fixture.database;
    let owner = &setup.fixture.owner;
    let pending = |result: kanto_contracts::attention::AttentionFeed| {
        result
            .rows
            .into_iter()
            .filter(|row| matches!(row.kind, AttentionKind::Changes { .. }))
            .map(|row| row.event_id)
            .collect::<Vec<_>>()
    };
    setup.edit_two_files();
    let first = pending(feed(db, owner, Outside::default(), 0).await.unwrap());
    assert_eq!(first.len(), 1);
    assert_eq!(
        pending(feed(db, owner, Outside::default(), 0).await.unwrap()),
        first
    );
    crate::storage::db::test_support::seed_user(db, "usr_other").await;
    let stranger = Principal::verified("usr_other".into(), "admin".into());
    assert!(pending(feed(db, &stranger, Outside::default(), 0).await.unwrap()).is_empty());
    let root = setup.fixture.data_dir();
    let store =
        crate::storage::installed::DurableStore::from_test_database(db.clone(), root.clone());
    let resources = crate::resources::RuntimeResources::from_store(store, &root).unwrap();
    let caller = crate::identity::caller::test_support::caller(&resources, OWNER)
        .await
        .unwrap();
    dismiss(&caller, &first[0], 0).await.unwrap();
    assert!(pending(feed(db, owner, Outside::default(), 0).await.unwrap()).is_empty());
    std::fs::write(
        setup.copy.join("README.md"),
        "a different edit
",
    )
    .unwrap();
    let second = pending(feed(db, owner, Outside::default(), 0).await.unwrap());
    assert_eq!(second.len(), 1);
    assert_ne!(first, second);
    setup.discard().await.unwrap();
    assert!(pending(feed(db, owner, Outside::default(), 0).await.unwrap()).is_empty());
}

fn merges(folder: &std::path::Path) -> usize {
    run_git(folder, &["rev-list", "--merges", "--count", "HEAD"])
        .trim()
        .parse()
        .unwrap()
}

#[tokio::test]
async fn bot_changes_list_the_files_a_worktree_copy_changed() {
    let setup = Setup::new("changes-list", "worktree").await;
    assert!(setup.changes().await.is_empty());

    setup.edit_two_files();
    let pool = setup
        .fixture
        .database
        .sqlite_pool()
        .expect("sqlite fixture");
    let record: i64 =
        sqlx::query_scalar("insert into projects(title,location) values('Work','x') returning id")
            .fetch_one(pool)
            .await
            .unwrap();
    sqlx::query(
        "insert into project_directories(principal_id,project_id,directory_id) values($1,$2,$3)",
    )
    .bind(OWNER)
    .bind(record)
    .bind(&setup.project.id)
    .execute(pool)
    .await
    .unwrap();
    let chat: i64 =
        sqlx::query_scalar("insert into chats(title,project_id) values('Work',$1) returning id")
            .bind(record)
            .fetch_one(pool)
            .await
            .unwrap();
    sqlx::query("insert into chat_bots(chat_id,bot_id,position) values($1,$2,0)")
        .bind(chat)
        .bind(&setup.bot.id)
        .execute(pool)
        .await
        .unwrap();
    let listed = setup.changes().await;
    assert_eq!(listed.len(), 1);
    let change = &listed[0];
    assert_eq!(change.bot_id, setup.bot.id);
    assert_eq!(change.project_id, setup.project.id);
    assert_eq!(change.path, setup.copy.to_string_lossy());
    assert!(copies::is_worktree(&setup.copy));
    assert!(change.branch.as_deref().unwrap().starts_with("bot/"));
    assert_eq!((change.files, change.added, change.removed), (2, 2, 1));
    let mut paths = change.paths.clone();
    paths.sort();
    assert_eq!(paths, ["README.md", "src/main.rs"]);
    assert_eq!(change.chat_id, Some(chat));
    assert!(change.updated_at > 0);

    // A new file counts, and so does work the bot already committed.
    std::fs::write(setup.copy.join("notes.txt"), "one\ntwo\n").unwrap();
    run_git(&setup.copy, &["add", "README.md"]);
    run_git(&setup.copy, &["commit", "-q", "-m", "bot commit"]);
    let change = setup.changes().await.remove(0);
    assert_eq!((change.files, change.added, change.removed), (3, 4, 1));

    // Only six names are listed, however many files changed.
    for index in 0..8 {
        std::fs::write(setup.copy.join(format!("extra-{index}.txt")), "x\n").unwrap();
    }
    let change = setup.changes().await.remove(0);
    assert_eq!(change.files, 11);
    assert_eq!(change.paths.len(), 6);

    // Replacing the project's history doesn't hide the copy or say it's clean.
    let new_head = run_git(
        &setup.folder,
        &["commit-tree", "HEAD^{tree}", "-m", "new root"],
    );
    run_git(
        &setup.folder,
        &["update-ref", "refs/heads/main", new_head.trim()],
    );
    let rows = setup.changes().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].project_id, setup.project.id);
    assert!(rows[0].comparison_unavailable);
}

#[tokio::test]
async fn bot_changes_discard_empties_the_list_and_resets_the_copy() {
    let setup = Setup::new("changes-discard", "worktree").await;
    setup.edit_two_files();
    std::fs::write(setup.copy.join("scratch.txt"), "tmp\n").unwrap();
    run_git(&setup.copy, &["commit", "-q", "-am", "bot commit"]);
    std::fs::write(setup.copy.join("later.txt"), "tmp\n").unwrap();
    assert_eq!(setup.changes().await.len(), 1);

    setup.discard().await.unwrap();
    assert!(setup.changes().await.is_empty());
    assert_eq!(
        std::fs::read_to_string(setup.copy.join("README.md")).unwrap(),
        "hello\n"
    );
    assert!(!setup.copy.join("later.txt").exists());
    // The copy is still the recorded folder, so a run can reopen it.
    grants::start_directory(
        &setup.fixture.database,
        &setup.fixture.data_dir(),
        OWNER,
        &setup.bot,
        &setup.project.id,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn bot_changes_merge_lands_a_merge_commit_in_the_project() {
    let setup = Setup::new("changes-merge", "worktree").await;
    for (key, value) in [
        ("author.name", "Fixture Author"),
        ("author.email", "author@example.test"),
        ("committer.name", "Fixture Committer"),
        ("committer.email", "committer@example.test"),
    ] {
        run_git(&setup.folder, &["config", key, value]);
    }
    setup.edit_two_files();
    let message = setup.merge().await.unwrap();
    assert!(message.contains("2 files"), "{message}");
    assert!(message.contains("Research Bot"), "{message}");
    assert_eq!(merges(&setup.folder), 1);
    for revision in ["HEAD", "HEAD^2"] {
        assert_eq!(
            run_git(
                &setup.folder,
                &["show", "-s", "--format=%an <%ae> / %cn <%ce>", revision],
            )
            .trim(),
            "Fixture Author <author@example.test> / Fixture Committer <committer@example.test>"
        );
    }
    let subject = run_git(&setup.copy, &["log", "-2", "--format=%s", "--no-merges"]);
    assert!(subject.contains("Bot Research Bot: 2 files"), "{subject}");
    assert_eq!(
        std::fs::read_to_string(setup.folder.join("README.md")).unwrap(),
        "hello\nworld\n"
    );
    assert_eq!(
        run_git(&setup.folder, &["status", "--porcelain"]).trim(),
        ""
    );
    // The copy now sits on the merged project, and nothing is left to review.
    assert_eq!(
        run_git(&setup.copy, &["rev-parse", "HEAD"]),
        run_git(&setup.folder, &["rev-parse", "HEAD"])
    );
    assert!(setup.changes().await.is_empty());
    assert!(setup
        .merge()
        .await
        .unwrap_err()
        .to_string()
        .contains("no changes"));
}

#[tokio::test]
async fn bot_changes_merge_refuses_a_project_with_uncommitted_changes() {
    let setup = Setup::new("changes-dirty", "worktree").await;
    setup.edit_two_files();
    std::fs::write(setup.folder.join("README.md"), "owner is editing\n").unwrap();
    let error = setup.merge().await.unwrap_err().to_string();
    assert!(error.contains("uncommitted changes"), "{error}");
    assert_eq!(merges(&setup.folder), 0);
    // Nothing moved: the owner's edit and the bot's work are both still there.
    assert_eq!(
        std::fs::read_to_string(setup.folder.join("README.md")).unwrap(),
        "owner is editing\n"
    );
    assert_eq!(setup.changes().await[0].files, 2);
    assert_eq!(
        run_git(&setup.copy, &["rev-list", "--count", "HEAD"]).trim(),
        "1"
    );
}

#[tokio::test]
async fn bot_changes_merge_leaves_an_existing_merge_alone() {
    let setup = Setup::new("changes-existing-merge", "worktree").await;
    run_git(
        &setup.copy,
        &["commit", "--allow-empty", "-qm", "another commit"],
    );
    let head = run_git(&setup.copy, &["rev-parse", "HEAD"]);
    run_git(
        &setup.folder,
        &["merge", "--no-ff", "--no-commit", head.trim()],
    );
    assert!(run_git(&setup.folder, &["status", "--porcelain"]).is_empty());
    let pending = run_git(&setup.folder, &["rev-parse", "MERGE_HEAD"]);
    setup.edit_two_files();

    let error = setup.merge().await.unwrap_err().to_string();
    assert!(error.contains("current merge"), "{error}");
    assert_eq!(
        run_git(&setup.folder, &["rev-parse", "MERGE_HEAD"]),
        pending
    );
    assert_eq!(run_git(&setup.copy, &["rev-parse", "HEAD"]), head);
}

#[tokio::test]
async fn bot_changes_merge_conflicts_leave_the_project_unchanged() {
    let setup = Setup::new("changes-conflict", "worktree").await;
    std::fs::write(setup.copy.join("README.md"), "bot says hi\n").unwrap();
    std::fs::write(setup.folder.join("README.md"), "owner says hi\n").unwrap();
    run_git(&setup.folder, &["commit", "-q", "-am", "owner edit"]);
    let before = run_git(&setup.folder, &["rev-parse", "HEAD"]);

    let error = setup.merge().await.unwrap_err().to_string();
    assert!(error.contains("conflicts in README.md"), "{error}");
    assert_eq!(run_git(&setup.folder, &["rev-parse", "HEAD"]), before);
    assert_eq!(
        run_git(&setup.folder, &["status", "--porcelain"]).trim(),
        ""
    );
    assert_eq!(merges(&setup.folder), 0);
    // The bot's work was committed on its branch, so nothing is lost.
    assert_eq!(setup.changes().await[0].files, 1);
}

#[tokio::test]
async fn bot_changes_plain_copies_list_and_discard_but_never_merge() {
    let setup = Setup::new("changes-plain", "plain_copy").await;
    assert!(!copies::is_worktree(&setup.copy));
    assert!(setup.changes().await.is_empty());
    setup.edit_two_files();
    std::fs::write(setup.copy.join("new.txt"), "a\nb\nc\n").unwrap();

    let change = setup.changes().await.remove(0);
    assert!(!copies::is_worktree(&setup.copy));
    assert_eq!(change.branch, None);
    assert_eq!((change.files, change.added, change.removed), (3, 5, 1));

    let error = setup.merge().await.unwrap_err().to_string();
    assert_eq!(error, "Merge needs a Git worktree copy.");
    assert!(!setup.folder.join(".git").exists());
    assert_eq!(
        std::fs::read_to_string(setup.folder.join("README.md")).unwrap(),
        "hello\n"
    );
    assert_eq!(
        std::fs::read_to_string(setup.folder.join("src/main.rs")).unwrap(),
        "fn main() {}\n"
    );
    assert!(!setup.folder.join("new.txt").exists());

    setup.discard().await.unwrap();
    assert!(setup.changes().await.is_empty());
    assert_eq!(
        std::fs::read_to_string(setup.copy.join("README.md")).unwrap(),
        "hello\n"
    );
    assert!(!setup.copy.join("new.txt").exists());
    // The remade folder is recorded, so a run reopens it.
    grants::start_directory(
        &setup.fixture.database,
        &setup.fixture.data_dir(),
        OWNER,
        &setup.bot,
        &setup.project.id,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn discard_keeps_changes_newer_than_the_reviewed_copy() {
    let setup = Setup::new("changes-stale", "worktree").await;
    setup.edit_two_files();
    let database = &setup.fixture.database;
    let owner = &setup.fixture.owner;
    let (_, revision) = changes::list_with_revision(database, owner, None)
        .await
        .unwrap()
        .remove(0);
    std::fs::write(setup.copy.join("new.txt"), "new work\n").unwrap();

    let error = changes::discard(&setup.caller, setup.target(), Some(revision))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("The copy changed"));
    assert_eq!(
        std::fs::read_to_string(setup.copy.join("new.txt")).unwrap(),
        "new work\n"
    );

    let (_, current) = changes::list_with_revision(database, owner, None)
        .await
        .unwrap()
        .remove(0);
    changes::discard(&setup.caller, setup.target(), Some(current))
        .await
        .unwrap();
    assert!(!setup.copy.join("new.txt").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn plain_discard_checks_ignored_files_and_links() {
    let setup = Setup::new("changes-plain-stale", "plain_copy").await;
    setup.edit_two_files();
    std::fs::write(setup.copy.join(".gitignore"), "output.log\n").unwrap();
    let database = &setup.fixture.database;
    let owner = &setup.fixture.owner;
    let output = setup.copy.join("output.log");
    let link = setup.copy.join("link");
    std::fs::write(&output, "initial").unwrap();
    for path in [&output, &link] {
        let (_, revision) = changes::list_with_revision(database, owner, None)
            .await
            .unwrap()
            .remove(0);
        if path == &output {
            std::fs::write(path, "new output").unwrap();
        } else {
            std::os::unix::fs::symlink("README.md", path).unwrap();
        }
        let error = changes::discard(&setup.caller, setup.target(), Some(revision))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("The copy changed"));
        assert!(path.exists());
    }
    assert_eq!(std::fs::read_to_string(output).unwrap(), "new output");
    assert_eq!(
        std::fs::read_link(link).unwrap(),
        PathBuf::from("README.md")
    );
}

#[tokio::test]
async fn one_bots_changes_are_only_its_own_copies() {
    let setup = Setup::new("changes-one-bot", "worktree").await;
    setup.edit_two_files();
    let database = &setup.fixture.database;
    let owner = &setup.fixture.owner;
    let mine = changes::list_for_bot(database, owner, &setup.bot.id)
        .await
        .unwrap();
    assert_eq!(mine, setup.changes().await);
    assert_eq!(mine.len(), 1);
    assert_eq!(
        (mine[0].bot_id.as_str(), mine[0].files),
        (setup.bot.id.as_str(), 2)
    );
    let mut other =
        super::projects_tests::bot_with(BotProjects::chosen(vec![grant(&setup.project)]));
    other.id = "bot_other".into();
    crate::storage::db::queries::bots::insert(database, OWNER, &other)
        .await
        .unwrap();
    assert!(changes::list_for_bot(database, owner, &other.id)
        .await
        .unwrap()
        .is_empty());
    let stranger = Principal::verified("usr_other".into(), "admin".into());
    assert!(changes::list_for_bot(database, &stranger, &setup.bot.id)
        .await
        .is_err());
}

#[tokio::test]
async fn bot_changes_refuse_other_owners_live_grants_and_swapped_folders() {
    let setup = Setup::new("changes-refuse", "worktree").await;
    setup.edit_two_files();
    let stranger = Principal::verified("usr_other".into(), "admin".into());
    let database = &setup.fixture.database;
    assert!(changes::list(database, &stranger).await.unwrap().is_empty());
    crate::storage::db::test_support::seed_user(database, "usr_other").await;
    let stranger = caller(&setup.fixture.resources, "usr_other").await.unwrap();
    let error = changes::discard(&stranger, setup.target(), None)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("not available"), "{error}");

    let unknown = BotChangeTarget {
        bot_id: setup.bot.id.clone(),
        project_id: "missing".into(),
    };
    let error = changes::merge(&setup.caller, unknown)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("can't use"), "{error}");

    // A copy folder that was swapped for another is not touched.
    let aside = setup.copy.with_extension("aside");
    std::fs::rename(&setup.copy, &aside).unwrap();
    std::fs::create_dir_all(&setup.copy).unwrap();
    let changes = setup.changes().await;
    assert_eq!(changes.len(), 1);
    assert!(changes[0].scan_fault.is_some());
    let error = setup.discard().await.unwrap_err().to_string();
    assert!(error.contains("no longer the folder"), "{error}");
    assert!(aside.join("README.md").is_file());
}

#[tokio::test]
async fn bot_changes_merge_and_discard_wait_for_an_active_run() {
    let setup = Setup::new("changes-busy", "worktree").await;
    setup.edit_two_files();
    let pool = setup
        .fixture
        .database
        .sqlite_pool()
        .expect("sqlite fixture");
    let chat: i64 = sqlx::query_scalar("insert into chats(title) values('Work') returning id")
        .fetch_one(pool)
        .await
        .unwrap();
    let request = serde_json::json!({"bot_id": setup.bot.id, "workspace_id": setup.project.id});
    let request = request.to_string();
    for (id, state) in [("done", "completed"), ("busy", "queued")] {
        sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status) values($1,$2,$3,'running',$4)")
            .bind(id)
            .bind(chat)
            .bind(&request)
            .bind(state)
            .execute(pool)
            .await
            .unwrap();
    }
    // A settled run does not block anything; a queued one does.

    let message = "The bot is still working here. Try again when it finishes.";
    assert_eq!(setup.discard().await.unwrap_err().to_string(), message);
    assert_eq!(setup.merge().await.unwrap_err().to_string(), message);
    assert_eq!(merges(&setup.folder), 0);
    assert_eq!(
        std::fs::read_to_string(setup.copy.join("README.md")).unwrap(),
        "hello\nworld\n"
    );
    assert_eq!(setup.changes().await[0].files, 2);

    // A container also writes its secondary mounts, even without a workspace.
    let request = serde_json::json!({
        "bot_id": setup.bot.id,
        "engine": {"kind": "container", "network": true, "desktop": true},
    });
    sqlx::query("update agent_runs set request_json=$1 where id='busy'")
        .bind(request.to_string())
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(setup.discard().await.unwrap_err().to_string(), message);
    assert_eq!(setup.merge().await.unwrap_err().to_string(), message);

    // Once the run settles, the same calls go through.
    sqlx::query("update agent_runs set lifecycle_status='failed' where id='busy'")
        .execute(pool)
        .await
        .unwrap();
    setup.discard().await.unwrap();
    assert!(setup.changes().await.is_empty());
}

#[tokio::test]
async fn interrupted_plain_discard_restores_the_recorded_copy() {
    let setup = Setup::new("interrupted-discard", "plain_copy").await;
    setup.edit_two_files();
    // Stop after replacing the live path, before recording the new inode.
    let aside = copies::discarded_path(&setup.copy);
    std::fs::rename(&setup.copy, &aside).unwrap();
    std::fs::create_dir(&setup.copy).unwrap();

    let opened = grants::start_directory(
        &setup.fixture.database,
        &setup.fixture.data_dir(),
        OWNER,
        &setup.bot,
        &setup.project.id,
    )
    .await
    .unwrap();
    assert_eq!(opened.read("README.md").unwrap(), "hello\nworld\n");
    assert!(!aside.exists());
}

#[tokio::test]
async fn large_changed_files_are_counted_without_line_previews() {
    let setup = Setup::new("large-copy-file", "plain_copy").await;
    use tokio::io::AsyncReadExt;

    let lines = "x\n".repeat(1024 * 1024 + 1);
    let mut source = tokio::io::repeat(b'x').take(lines.len() as u64);
    assert!(changes::preview_bytes(&mut source).await.unwrap().is_none());
    // Probe at most one byte past the cap, even from a reader with more data.
    assert_eq!(source.limit(), 1);
    std::fs::write(setup.folder.join("big.txt"), &lines).unwrap();
    std::fs::write(setup.copy.join("big.txt"), &lines).unwrap();
    assert!(setup.changes().await.is_empty());

    {
        use std::io::{Seek as _, Write as _};
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .open(setup.copy.join("big.txt"))
            .unwrap();
        file.seek(std::io::SeekFrom::End(-2)).unwrap();
        file.write_all(b"y").unwrap();
    }
    let change = setup.changes().await.remove(0);
    assert_eq!((change.files, change.added, change.removed), (1, 0, 0));
    assert_eq!(change.paths, ["big.txt"]);
}
