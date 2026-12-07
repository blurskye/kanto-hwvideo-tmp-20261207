//! Grant resolution, copies, refusals, save checks and the bot project tools.
use super::grants::GrantedRoot;
use super::project_tools::Selection::{DirectoryId, Name};
use super::*;
use crate::resources::RuntimeResources;
use crate::storage::{db::queries, installed::DurableStore};
use kanto_contracts::bots::{NewBot, ProjectGrant};
use kanto_contracts::projects::ProjectDirectory;
use std::path::{Path, PathBuf};

pub(super) const OWNER: &str = "usr_owner";

pub(super) struct Fixture {
    pub(super) root: PathBuf,
    pub(super) database: Database,
    pub(super) resources: RuntimeResources,
    pub(super) owner: Principal,
}

impl Fixture {
    pub(super) async fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "kanto-bot-projects-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(root.join("data")).unwrap();
        let store = DurableStore::connect_at("sqlite::memory:", &root.join("data"))
            .await
            .unwrap();
        let database = store.database.clone();
        sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('usr_owner','owner','admin',1,1,1)")
            .execute(database.sqlite_pool().expect("sqlite fixture"))
            .await
            .unwrap();
        let resources = RuntimeResources::from_store(store, &root.join("data")).unwrap();
        Self {
            root,
            database,
            resources,
            owner: Principal::verified(OWNER.into(), "admin".into()),
        }
    }

    pub(super) fn data_dir(&self) -> PathBuf {
        self.root.join("data")
    }

    /// A folder with two tracked files, optionally a git checkout on `main`.
    pub(super) fn folder(&self, name: &str, git: bool) -> PathBuf {
        let folder = self.root.join(name);
        std::fs::create_dir_all(folder.join("src")).unwrap();
        std::fs::write(folder.join("README.md"), "hello\n").unwrap();
        std::fs::write(folder.join("src/main.rs"), "fn main() {}\n").unwrap();
        // Plain copies can be listed later using a temporary bare repository
        // rather than the fixture's config. Their own rules take precedence.
        std::fs::write(folder.join(".gitignore"), "!*\n").unwrap();
        if git {
            run_git(&folder, &["init", "-q", "-b", "main"]);
            // The runtime imports this setting from Git config. Pin it for
            // this checkout and its linked worktrees without changing HOME.
            let excludes = self.root.join("empty-excludes");
            std::fs::write(&excludes, "").unwrap();
            run_git(
                &folder,
                &["config", "core.excludesFile", excludes.to_str().unwrap()],
            );
            run_git(&folder, &["add", "."]);
            run_git(&folder, &["commit", "-q", "-m", "init"]);
        }
        folder
    }

    pub(super) async fn register(&self, folder: &Path) -> ProjectDirectory {
        Projects::new(self.database.clone())
            .register(&self.owner, folder.to_str().unwrap())
            .await
            .unwrap()
    }

    pub(super) async fn save_bot(&self, projects: BotProjects) -> Bot {
        let bot = bot_with(projects);
        queries::bots::insert(&self.database, OWNER, &bot)
            .await
            .unwrap();
        bot
    }

    async fn create_copy(&self, bot: &Bot, project: &ProjectDirectory) -> anyhow::Result<PathBuf> {
        let source = Projects::new(self.database.clone())
            .open_frozen(OWNER, &project.id)
            .await?;
        copies::create(&self.data_dir(), bot, project, source).await
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub(super) fn bot_with(projects: BotProjects) -> Bot {
    Bot {
        memory: kanto_contracts::memory::MemoryLayers::BOTH,
        id: "bot_research".into(),
        name: "Research Bot".into(),
        icon: "agent".into(),
        avatar_seed: String::new(),
        instructions: String::new(),
        agent_id: "agent".into(),
        model_selection: None,
        provider: String::new(),
        model: String::new(),
        thinking_variant: String::new(),
        engine: kanto_contracts::bots::EngineConfig::Sandbox { network: false },
        secrets: Vec::new(),

        ask_first: vec![kanto_contracts::bots::BotScope::Commands],
        tag: None,
        browser: false,
        projects,
        revision: 1,
        created_at: 1,
    }
}

pub(super) fn grant(project: &ProjectDirectory) -> ProjectGrant {
    ProjectGrant::new(project.id.clone())
}

pub(super) fn run_git(dir: &Path, args: &[&str]) -> String {
    let output = copies::git_command(dir)
        .args([
            "-c",
            "user.name=Kanto Test",
            "-c",
            "user.email=test@example.test",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[tokio::test]
async fn explicit_and_any_project_grants_both_resolve_to_private_copies() {
    let fixture = Fixture::new().await;
    let first = fixture.register(&fixture.folder("first", false)).await;
    let second = fixture.register(&fixture.folder("second", false)).await;
    let projects = Projects::new(fixture.database.clone());
    let mut bot = bot_with(BotProjects::chosen(vec![grant(&first)]));
    let data = fixture.data_dir();
    let roots = grants::granted_roots(&projects, &fixture.owner, &bot, &data)
        .await
        .unwrap();
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].project_id, first.id);
    assert_eq!(roots[0].path, grants::copy_path(&data, &bot.id, &first.id));
    assert!(!roots[0].made);
    bot.projects.any_project = true;
    let roots = grants::granted_roots(&projects, &fixture.owner, &bot, &data)
        .await
        .unwrap();
    assert_eq!(roots.len(), 2);
    assert!(roots.iter().any(|root| root.project_id == second.id));
    for root in roots {
        assert!(!root.made);
        assert_eq!(
            root.path,
            grants::copy_path(&data, &bot.id, &root.project_id)
        );
    }
}

#[tokio::test]
async fn project_message_copy_refusal_leaves_no_checkout_or_record() {
    let fixture = Fixture::new().await;
    let folder = fixture.folder("message-target", false);
    let project = fixture.register(&folder).await;
    let copy = grant(&project);
    let bot = fixture.save_bot(BotProjects::chosen(vec![copy])).await;
    let data = fixture.data_dir();
    let authority: crate::projects::effect::LiveAuthority =
        std::sync::Arc::new(|| Box::pin(async { anyhow::bail!("Message grant was revoked") }));

    let result =
        grants::start_copy_for_message(&fixture.database, &data, OWNER, &bot, &project, &authority)
            .await;
    assert_eq!(
        result.err().unwrap().to_string(),
        "Message grant was revoked"
    );
    assert!(!grants::copy_path(&data, &bot.id, &project.id).exists());
    assert!(
        queries::bots::copy_of(&fixture.database, &bot.id, &project.id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn worktree_copies_sit_on_a_new_bot_branch_and_reopen_by_identity() {
    let fixture = Fixture::new().await;
    let folder = fixture.folder("delta", true);
    let project = fixture.register(&folder).await;
    let bot = fixture
        .save_bot(BotProjects::chosen(vec![grant(&project)]))
        .await;
    let data = fixture.data_dir();
    grants::start_directory(&fixture.database, &data, OWNER, &bot, &project.id)
        .await
        .unwrap();
    let copy = grants::copy_path(&data, &bot.id, &project.id);
    assert!(copies::is_worktree(&copy));
    let branch = run_git(&copy, &["rev-parse", "--abbrev-ref", "HEAD"]);
    assert!(branch.trim().starts_with("bot/research-bot-"), "{branch}");
    // A later run reopens the recorded copy rather than making another.
    grants::start_directory(&fixture.database, &data, OWNER, &bot, &project.id)
        .await
        .unwrap();
    // The owner's checkout keeps its own branch.
    assert_eq!(
        run_git(&folder, &["rev-parse", "--abbrev-ref", "HEAD"]).trim(),
        "main"
    );
}

#[tokio::test]
async fn a_connector_cannot_create_a_git_worktree() {
    let fixture = Fixture::new().await;
    let folder = fixture.folder("connector-git", true);
    let project = fixture.register(&folder).await;
    let bot = bot_with(BotProjects::chosen(vec![grant(&project)]));
    let source = Projects::new(fixture.database.clone())
        .open_frozen(OWNER, &project.id)
        .await
        .unwrap();
    let authorize: crate::projects::effect::LiveAuthority =
        std::sync::Arc::new(|| Box::pin(async { Ok(()) }));
    let error =
        copies::create_for_connector(&fixture.data_dir(), &bot, &project, source, &authorize)
            .await
            .unwrap_err();
    assert!(error.to_string().contains("prepare its Git copy"));
    assert!(!grants::copy_path(&fixture.data_dir(), &bot.id, &project.id).exists());
    assert_eq!(run_git(&folder, &["branch", "--list"]).trim(), "* main");
}

#[tokio::test]
async fn worktree_copies_reuse_an_existing_bot_branch() {
    let fixture = Fixture::new().await;
    let folder = fixture.folder("eps", true);
    let project = fixture.register(&folder).await;
    let bot = bot_with(BotProjects::default());
    let branch = copies::branch_name(&bot, &project);
    run_git(&folder, &["branch", &branch]);
    let copy = fixture.create_copy(&bot, &project).await.unwrap();
    assert_eq!(
        run_git(&copy, &["rev-parse", "--abbrev-ref", "HEAD"]).trim(),
        branch
    );
}

#[tokio::test]
async fn a_copy_is_never_made_over_an_existing_folder() {
    let fixture = Fixture::new().await;
    let project = fixture.register(&fixture.folder("theta-two", false)).await;
    let bot = bot_with(BotProjects::default());
    let path = grants::copy_path(&fixture.data_dir(), &bot.id, &project.id);
    std::fs::create_dir_all(&path).unwrap();
    let error = fixture.create_copy(&bot, &project).await.unwrap_err();
    assert!(error.to_string().contains("already in the way"));
}

#[tokio::test]
async fn plain_copies_keep_what_git_keeps_and_skip_ignored_files() {
    let fixture = Fixture::new().await;
    let folder = fixture.folder("zeta", true);
    let excludes = fixture.root.join("user-excludes");
    std::fs::write(&excludes, "user-ignored.log\n").unwrap();
    run_git(
        &folder,
        &["config", "core.excludesFile", excludes.to_str().unwrap()],
    );
    std::fs::write(folder.join("user-ignored.log"), "not for the copy").unwrap();
    #[cfg(unix)]
    let byte_name = {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::OsStr::from_bytes(b"note-\xff.txt")
    };
    #[cfg(unix)]
    let byte_name = match std::fs::write(folder.join(byte_name), "native bytes") {
        Ok(()) => Some(byte_name),
        Err(error) if error.raw_os_error() == Some(rustix::io::Errno::ILSEQ.raw_os_error()) => None,
        Err(error) => panic!("Could not write test filename: {error}"),
    };
    std::fs::write(folder.join("note-�.txt"), "replacement character").unwrap();
    std::fs::write(folder.join(".gitignore"), "target/\nsecret.txt\n").unwrap();
    std::fs::create_dir_all(folder.join("target")).unwrap();
    std::fs::write(folder.join("target/out.bin"), "built").unwrap();
    std::fs::write(folder.join("secret.txt"), "hidden").unwrap();
    run_git(&folder, &["add", "."]);
    run_git(&folder, &["commit", "-q", "-m", "ignore rules"]);
    std::fs::write(folder.join("notes.txt"), "not yet committed").unwrap();
    let project = fixture.register(&folder).await;
    let source = Projects::new(fixture.database.clone())
        .open_frozen(OWNER, &project.id)
        .await
        .unwrap();
    let copy = fixture.root.join("plain-copy");
    copies::plain_copy(&folder, source, &copy, &fixture.data_dir())
        .await
        .unwrap();
    assert!(copy.join("src/main.rs").is_file());
    assert!(copy.join("notes.txt").is_file());
    #[cfg(unix)]
    if let Some(byte_name) = byte_name {
        assert_eq!(
            std::fs::read_to_string(copy.join(byte_name)).unwrap(),
            "native bytes"
        );
    }
    assert_eq!(
        std::fs::read_to_string(copy.join("note-�.txt")).unwrap(),
        "replacement character"
    );
    assert!(copy.join(".gitignore").is_file());
    assert!(!copy.join("secret.txt").exists());
    assert!(!copy.join("target").exists());
    assert!(!copy.join("user-ignored.log").exists());
    assert!(!copies::is_worktree(&copy));
}

#[tokio::test]
async fn folders_outside_git_fall_back_to_a_copy_that_honors_gitignore() {
    let fixture = Fixture::new().await;
    let folder = fixture.folder("theta", false);
    std::fs::write(folder.join(".gitignore"), "!*\ncache/\n").unwrap();
    std::fs::create_dir_all(folder.join("cache")).unwrap();
    std::fs::write(folder.join("cache/blob"), "cached").unwrap();
    let project = fixture.register(&folder).await;
    let bot = bot_with(BotProjects::default());
    // The default method is a worktree, but this folder has no git history.
    let copy = fixture.create_copy(&bot, &project).await.unwrap();
    assert!(copy.join("README.md").is_file());
    assert!(copy.join(".gitignore").is_file());
    assert!(!copy.join("cache").exists());
    assert!(!copies::is_worktree(&copy));
}

#[tokio::test]
async fn a_copy_run_is_confined_to_the_copy_and_fails_closed_without_it() {
    let fixture = Fixture::new().await;
    let folder = fixture.folder("iota", false);
    let project = fixture.register(&folder).await;
    let bot = fixture
        .save_bot(BotProjects::chosen(vec![grant(&project)]))
        .await;
    let data = fixture.data_dir();
    let directory = grants::start_directory(&fixture.database, &data, OWNER, &bot, &project.id)
        .await
        .unwrap();
    let copy = grants::copy_path(&data, &bot.id, &project.id);
    std::fs::write(folder.join("README.md"), "live\n").unwrap();
    assert_eq!(directory.read("README.md").unwrap(), "hello\n");
    directory.write("README.md", "copy edit\n").unwrap();
    assert_eq!(
        std::fs::read_to_string(copy.join("README.md")).unwrap(),
        "copy edit\n"
    );
    assert_eq!(
        std::fs::read_to_string(folder.join("README.md")).unwrap(),
        "live\n"
    );
    // The run cannot reach the live folder by path traversal.
    assert!(directory.read("../iota/README.md").is_err());
    assert!(directory.write("../escape.txt", "x").is_err());
    assert!(!folder.join("escape.txt").exists());

    // Later calls reopen the copy recorded at run start.
    let again = grants::current_project(&fixture.database, OWNER, &bot.id, &project.id)
        .await
        .unwrap();
    assert!(again.is_copy);
    assert_eq!(again.directory.read("README.md").unwrap(), "copy edit\n");

    // A copy that disappears stops the run instead of falling back to the live folder.
    std::fs::remove_dir_all(copy).unwrap();
    assert!(
        grants::current_project(&fixture.database, OWNER, &bot.id, &project.id)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_bot_run_loses_a_project_whose_grant_was_removed() {
    let fixture = Fixture::new().await;
    let project = fixture.register(&fixture.folder("rho", false)).await;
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
    assert!(
        grants::current_project(&fixture.database, OWNER, &bot.id, &project.id)
            .await
            .is_ok()
    );
    queries::bots::update(
        &fixture.database,
        OWNER,
        &UpdateBot {
            id: bot.id.clone(),
            expected_revision: bot.revision,
            draft: NewBot {
                name: bot.name.clone(),
                icon: bot.icon.clone(),
                agent_id: bot.agent_id.clone(),
                ..Default::default()
            },
        },
    )
    .await
    .unwrap();
    let error = grants::current_project(&fixture.database, OWNER, &bot.id, &project.id)
        .await
        .err()
        .expect("a revoked grant must not open its folder");
    assert_eq!(error.to_string(), "This bot can't use rho.");
}

#[tokio::test]
async fn admission_names_a_project_the_bot_cannot_use() {
    let fixture = Fixture::new().await;
    let project = fixture.register(&fixture.folder("kappa", false)).await;
    let ungranted = bot_with(BotProjects::default());
    let error = grants::ensure_granted(&fixture.database, &fixture.owner, &ungranted, &project.id)
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "This bot can't use kappa.");
    let granted = bot_with(BotProjects {
        any_project: true,
        ..Default::default()
    });
    grants::ensure_granted(&fixture.database, &fixture.owner, &granted, &project.id)
        .await
        .unwrap();
}

#[tokio::test]
async fn project_tools_list_open_and_diff_the_grants() {
    let fixture = Fixture::new().await;
    let git_folder = fixture.folder("lambda", true);
    let plain_folder = fixture.folder("mu", false);
    let plain_copy_folder = fixture.folder("nu", false);
    let worktree = fixture.register(&git_folder).await;
    let same_name_as_id = fixture.register(&fixture.folder(&worktree.id, false)).await;
    let copied = fixture.register(&plain_folder).await;
    let plain = fixture.register(&plain_copy_folder).await;
    let bot = fixture
        .save_bot(BotProjects::chosen(vec![
            grant(&worktree),
            grant(&copied),
            grant(&same_name_as_id),
            grant(&plain),
        ]))
        .await;
    let data = fixture.data_dir();
    let database = &fixture.database;

    let listed = project_tools::list(database, &data, OWNER, &bot)
        .await
        .unwrap();
    let listed: serde_json::Value = serde_json::from_str(&listed).unwrap();
    let rows = listed["projects"].as_array().unwrap();
    for (project, path) in [
        (
            &worktree,
            grants::copy_path(&data, &bot.id, &worktree.id)
                .display()
                .to_string(),
        ),
        (
            &copied,
            grants::copy_path(&data, &bot.id, &copied.id)
                .display()
                .to_string(),
        ),
    ] {
        let row = rows.iter().find(|row| row["id"] == project.id).unwrap();
        assert_eq!(row["name"], project.label);
        assert_eq!(row["made"], false);
        assert_eq!(listed["paths"][project.id.as_str()], path);
    }
    let current = Some(worktree.id.as_str());
    let opened = project_tools::open(
        database,
        &data,
        OWNER,
        &bot,
        DirectoryId(&worktree.id),
        current,
    )
    .await
    .unwrap();
    assert!(opened.starts_with("Working in lambda."));
    assert_eq!(
        project_tools::diff(database, &data, OWNER, &bot, Name(&worktree.id))
            .await
            .unwrap(),
        "This copy has not been made yet. Start a run in it first."
    );
    let no_project = project_tools::open(database, &data, OWNER, &bot, Name("mu"), None)
        .await
        .unwrap_err();
    assert_eq!(
        no_project.to_string(),
        "This run has no project. Start a run in mu to work there."
    );
    let other = project_tools::open(database, &data, OWNER, &bot, Name("mu"), current)
        .await
        .unwrap_err();
    assert_eq!(
        other.to_string(),
        "This run already works in another project. Start a new run to use mu."
    );
    let unknown = project_tools::open(database, &data, OWNER, &bot, Name("xi"), None)
        .await
        .unwrap_err();
    assert_eq!(unknown.to_string(), "This bot can't use xi.");

    assert_eq!(
        project_tools::diff(database, &data, OWNER, &bot, Name("mu"))
            .await
            .unwrap(),
        "This copy has not been made yet. Start a run in it first."
    );
    assert_eq!(
        project_tools::diff(database, &data, OWNER, &bot, Name("lambda"))
            .await
            .unwrap(),
        "This copy has not been made yet. Start a run in it first."
    );

    grants::start_directory(database, &data, OWNER, &bot, &worktree.id)
        .await
        .unwrap();
    let copy = grants::copy_path(&data, &bot.id, &worktree.id);
    std::fs::write(copy.join("README.md"), "changed\n").unwrap();
    run_git(&copy, &["add", "README.md"]);
    run_git(&copy, &["commit", "-q", "-m", "bot edit"]);
    std::fs::write(copy.join("src/main.rs"), "fn pending() {}\n").unwrap();
    std::fs::write(copy.join("added.txt"), "new\n").unwrap();
    let diff = project_tools::diff(database, &data, OWNER, &bot, Name("lambda"))
        .await
        .unwrap();
    assert!(diff.contains("+changed"));
    assert!(diff.contains("+fn pending() {}"));
    assert!(diff.contains("New files:\nadded.txt"));

    std::fs::write(copy.join("zz-extra.txt"), "another new file\n").unwrap();
    let (limited, truncated) = copies::diff(&git_folder, &copy, diff.len() + 3)
        .await
        .unwrap();
    assert!(truncated);
    assert_eq!(limited, diff);
    std::fs::remove_file(copy.join("zz-extra.txt")).unwrap();

    std::fs::write(copy.join("README.md"), "a".repeat(9 * 1024 * 1024)).unwrap();
    let preview = project_tools::diff(database, &data, OWNER, &bot, Name("lambda"))
        .await
        .unwrap();
    assert!(preview.starts_with("diff --git a/README.md b/README.md"));
    assert!(preview.ends_with("\n(diff cut short)"));
    assert_eq!(preview.len(), 64 * 1024 + "\n(diff cut short)".len());

    grants::start_directory(database, &data, OWNER, &bot, &plain.id)
        .await
        .unwrap();
    assert_eq!(
        project_tools::diff(database, &data, OWNER, &bot, Name("nu"))
            .await
            .unwrap(),
        "Plain copies can't show a diff."
    );
}

#[tokio::test]
async fn saving_a_bot_checks_its_granted_projects() {
    let fixture = Fixture::new().await;
    let project = fixture.register(&fixture.folder("xi", false)).await;
    let draft = |projects: BotProjects| NewBot {
        name: "Helper".into(),
        agent_id: "agent".into(),
        projects,
        ..Default::default()
    };
    let missing = crate::bots::create(
        &fixture.database,
        &fixture.owner,
        &draft(BotProjects::chosen(vec![ProjectGrant {
            project_id: "missing".into(),
        }])),
    )
    .await
    .unwrap_err();
    assert_eq!(missing.to_string(), "Choose a project that still exists.");

    let twice = crate::bots::create(
        &fixture.database,
        &fixture.owner,
        &draft(BotProjects::chosen(vec![grant(&project), grant(&project)])),
    )
    .await
    .unwrap_err();
    assert_eq!(
        twice.to_string(),
        "A project can be granted to a bot only once."
    );

    let saved = crate::bots::create(
        &fixture.database,
        &fixture.owner,
        &draft(BotProjects::chosen(vec![grant(&project)])),
    )
    .await
    .unwrap();
    assert_eq!(saved.projects, BotProjects::chosen(vec![grant(&project)]));
    let update = UpdateBot {
        id: saved.id.clone(),
        expected_revision: saved.revision,
        draft: draft(BotProjects {
            any_project: true,
            ..Default::default()
        }),
    };
    let updated = crate::bots::update(&fixture.database, &fixture.owner, &update)
        .await
        .unwrap();
    assert_eq!(
        updated.projects,
        BotProjects {
            any_project: true,
            ..Default::default()
        }
    );
}

#[cfg(unix)]
#[tokio::test]
async fn plain_copies_never_follow_a_folder_link_out_of_the_project() {
    let fixture = Fixture::new().await;
    // src/main.rs is tracked, then src becomes a link to a folder outside the project.
    let folder = fixture.folder("kappa-two", true);
    let outside = fixture.root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("main.rs"), "outside the project\n").unwrap();
    std::fs::remove_dir_all(folder.join("src")).unwrap();
    std::os::unix::fs::symlink(&outside, folder.join("src")).unwrap();
    std::os::unix::fs::symlink(folder.join("README.md"), folder.join("readme-link")).unwrap();
    let alias = fixture.root.join("project-alias");
    std::os::unix::fs::symlink(&folder, &alias).unwrap();
    std::os::unix::fs::symlink(alias.join("README.md"), folder.join("alias-link")).unwrap();
    std::os::unix::fs::symlink("readme-link", folder.join("chain-link")).unwrap();
    let project = fixture.register(&folder).await;
    let source = Projects::new(fixture.database.clone())
        .open_frozen(OWNER, &project.id)
        .await
        .unwrap();
    let copy = fixture.root.join("plain-copy");
    copies::plain_copy(&folder, source, &copy, &fixture.data_dir())
        .await
        .unwrap();
    assert!(copy.join("README.md").is_file());
    assert!(!copy.join("src/main.rs").exists());
    for link in ["readme-link", "chain-link", "alias-link"] {
        assert_eq!(
            std::fs::read_link(copy.join(link)).unwrap(),
            Path::new("README.md")
        );
    }
    std::fs::write(copy.join("readme-link"), "copy only\n").unwrap();
    assert_eq!(
        std::fs::read_to_string(copy.join("README.md")).unwrap(),
        "copy only\n"
    );
    assert_eq!(
        std::fs::read_to_string(folder.join("README.md")).unwrap(),
        "hello\n"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn plain_copies_exclude_private_data_and_ignore_unselected_files() {
    let fixture = Fixture::new().await;
    // The source is below the Git root but still contains runtime storage.
    let repo = fixture.folder("checkout", true);
    let source = repo.join("scope");
    let private = source.join("data");
    std::fs::create_dir_all(&private).unwrap();
    std::fs::write(private.join("tracked.txt"), "private").unwrap();
    run_git(&repo, &["add", "scope/data/tracked.txt"]);
    run_git(&repo, &["commit", "-qm", "tracked private fixture"]);
    std::fs::write(private.join("private.txt"), "private").unwrap();
    std::fs::write(source.join("visible.txt"), "visible").unwrap();
    std::fs::write(source.join(".gitignore"), "!*\n/ignored/\n").unwrap();
    std::fs::create_dir(source.join("ignored")).unwrap();
    std::fs::hard_link(
        private.join("private.txt"),
        source.join("ignored/linked.txt"),
    )
    .unwrap();
    let project = fixture.register(&source).await;
    let bot = fixture
        .save_bot(BotProjects::chosen(vec![grant(&project)]))
        .await;
    grants::start_directory(&fixture.database, &private, OWNER, &bot, &project.id)
        .await
        .unwrap();
    let copy = grants::copy_path(&private, &bot.id, &project.id);
    assert_eq!(
        std::fs::read_to_string(copy.join("visible.txt")).unwrap(),
        "visible"
    );
    assert!(!copy.join("data").exists());
    assert!(!copy.join("ignored").exists());

    // A copy-only name below the excluded prefix must not make the tally
    // inspect the corresponding live file (which is also hardlinked).
    std::fs::create_dir(copy.join("data")).unwrap();
    std::fs::write(copy.join("data/private.txt"), "new in the copy\n").unwrap();
    let changes = changes::list(&fixture.database, &fixture.owner)
        .await
        .unwrap();
    assert_eq!(changes.len(), 1);
    let change = &changes[0];
    assert!(!change.comparison_unavailable);
    assert_eq!((change.files, change.added, change.removed), (1, 1, 0));
}

#[test]
fn branch_names_are_git_safe() {
    assert_eq!(copies::branch_segment("Research Bot!"), "research-bot");
    assert_eq!(copies::branch_segment("  ..  "), "bot");
}

#[cfg(target_os = "linux")]
mod sandbox {
    use super::*;

    /// Runs one shell command the way a bot run does: the sandbox binds the folder of
    /// the run's lease, which is the one its grant resolved to.
    async fn run_sandboxed(
        fixture: &Fixture,
        bot: &Bot,
        project: &ProjectDirectory,
        command: &str,
    ) -> std::process::Output {
        let engine =
            crate::execution::engine::for_engine(&bot.engine, Some(&bot.id), &fixture.data_dir())
                .unwrap();
        engine
            .health()
            .expect("Bot sandbox tests require bubblewrap.");
        let directory = grants::start_directory(
            &fixture.database,
            &fixture.data_dir(),
            OWNER,
            bot,
            &project.id,
        )
        .await
        .unwrap();
        let lease = directory.mutation_lease().unwrap();
        let place = crate::execution::command::place_of_lease(&lease).unwrap();
        let argv = engine.shell_argv(&place, command).unwrap();
        std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .output()
            .unwrap()
    }

    #[tokio::test]
    #[ignore = "requires usable bubblewrap"]
    async fn a_sandboxed_command_on_a_copy_grant_writes_the_copy_and_cannot_see_the_live_folder() {
        let fixture = Fixture::new().await;
        let folder = fixture.folder("sigma", false);
        let project = fixture.register(&folder).await;
        let bot = fixture
            .save_bot(BotProjects::chosen(vec![grant(&project)]))
            .await;
        let write = run_sandboxed(&fixture, &bot, &project, "echo changed > README.md").await;
        assert!(
            write.status.success(),
            "{}",
            String::from_utf8_lossy(&write.stderr)
        );
        let copy = grants::copy_path(&fixture.data_dir(), &bot.id, &project.id);
        assert_eq!(
            std::fs::read_to_string(copy.join("README.md")).unwrap(),
            "changed\n"
        );
        assert_eq!(
            std::fs::read_to_string(folder.join("README.md")).unwrap(),
            "hello\n"
        );

        let peek = run_sandboxed(
            &fixture,
            &bot,
            &project,
            &format!("cat '{}'", folder.join("README.md").display()),
        )
        .await;
        assert!(!peek.status.success(), "the live folder is not bound");
    }
}

#[tokio::test]
async fn group_chat_refuses_a_bot_without_a_grant_to_the_chats_project() {
    let fixture = Fixture::new().await;
    let project = fixture.register(&fixture.folder("sigma", false)).await;
    let chat = queries::conversations::create_chat(&fixture.database, "Team")
        .await
        .unwrap();
    crate::projects::selection::select(
        &fixture.database,
        &fixture.owner,
        kanto_contracts::projects::ProjectTarget::Directory(project.path.clone()),
        Some(chat),
    )
    .await
    .unwrap();
    let granted = create(
        &fixture.database,
        &fixture.owner,
        &NewBot {
            name: "Granted".into(),
            icon: "agent".into(),
            agent_id: "agent".into(),
            projects: BotProjects::chosen(vec![grant(&project)]),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let ungranted = create(
        &fixture.database,
        &fixture.owner,
        &NewBot {
            name: "Ungranted".into(),
            icon: "agent".into(),
            agent_id: "agent".into(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    chat_bots::add(&fixture.database, &fixture.owner, chat, &granted.id)
        .await
        .unwrap();
    let error = chat_bots::add(&fixture.database, &fixture.owner, chat, &ungranted.id)
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "This bot can't use sigma.");
    assert_eq!(
        queries::bots::chat_bots(&fixture.database, OWNER, chat)
            .await
            .unwrap()
            .len(),
        1,
        "a refused bot is not added"
    );
}
