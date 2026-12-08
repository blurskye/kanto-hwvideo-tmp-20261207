use super::*;
use std::fs;

struct Sandbox {
    root: PathBuf,
    locations: Locations,
}

impl Sandbox {
    fn new(with_project: bool) -> Self {
        let root = std::env::temp_dir().join(format!("kanto-skills-{}", uuid::Uuid::new_v4()));
        let project = root.join("project");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(root.join("home")).unwrap();
        let locations = Locations {
            data_dir: root.join("data"),
            home: Some(root.join("home")),
            project: with_project.then_some(project),
            opened_project: None,
        };
        Self { root, locations }
    }

    fn skill(&self, dir: &str, name: &str, description: &str) -> PathBuf {
        let folder = self.root.join(dir).join(name);
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {description}\n---\nDo the thing.\n"),
        )
        .unwrap();
        folder
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[tokio::test]
async fn settings_rejects_a_replaced_registered_project() {
    use kanto_contracts::skills::SkillListingScope;

    let sandbox = Sandbox::new(true);
    let fixture = crate::storage::db::test_support::Fixture::canonical().await;
    crate::storage::db::migrations::canonical::migrate(&fixture.database)
        .await
        .unwrap();
    crate::storage::db::test_support::seed_user(&fixture.database, "owner").await;
    let principal = crate::identity::Principal::verified("owner".into(), "admin".into());
    let projects = crate::projects::Projects::new(fixture.database.clone());
    let project = sandbox.root.join("project");
    let registered = projects
        .register(&principal, project.to_str().unwrap())
        .await
        .unwrap();
    fs::rename(&project, sandbox.root.join("original")).unwrap();
    let settings =
        settings::SkillSettings::new(fixture.database.clone(), sandbox.root.join("data"));
    fs::create_dir(&project).unwrap();
    assert!(settings
        .list_page(
            &principal,
            SkillListingScope::Project(registered.id.clone()).first_page()
        )
        .await
        .is_err());
    fs::remove_dir(&project).unwrap();
    std::os::unix::fs::symlink(sandbox.root.join("original"), &project).unwrap();
    assert!(settings
        .list_page(
            &principal,
            SkillListingScope::Project(registered.id).first_page()
        )
        .await
        .is_err());
}

#[tokio::test]
async fn all_projects_lists_only_granted_copies_and_the_callers_personal_locations() {
    use crate::{identity::Principal, projects::Projects, storage::db};
    use kanto_contracts::skills::{SkillListingRequest, SkillListingScope};

    let sandbox = Sandbox::new(false);
    let fixture = db::test_support::Fixture::canonical().await;
    let database = &fixture.database;
    db::migrations::canonical::migrate(database).await.unwrap();
    db::test_support::seed_user(database, "owner").await;
    db::test_support::seed_user(database, "stranger").await;
    let owner = Principal::verified("owner".into(), "admin".into());
    let stranger = Principal::verified("stranger".into(), "admin".into());
    let projects = Projects::new(database.clone());
    let settings =
        settings::SkillSettings::new(database.clone(), sandbox.locations.data_dir.clone());
    let personal = sandbox.skill("data/skills", "review", "My review.");
    let mut allowed = Vec::new();
    for (label, principal) in [
        ("one", &owner),
        ("two", &owner),
        ("forgotten", &owner),
        ("denied", &stranger),
    ] {
        let path = sandbox.skill(&format!("{label}/.agents/skills"), "review", label);
        let root = sandbox.root.join(label);
        let grant = projects
            .register(&owner, root.to_str().unwrap())
            .await
            .unwrap();
        let mut tx = database.write_transaction().await.unwrap();
        let record = db::queries::projects::create_owned_project(
            &mut tx,
            label,
            root.to_str().unwrap(),
            principal.user_id(),
        )
        .await
        .unwrap();
        db::queries::projects::bind_directory(&mut tx, owner.user_id(), record, &grant.id)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        if label == "forgotten" {
            let mut tx = database.write_transaction().await.unwrap();
            let project = kanto_contracts::projects::SavedProjectIdentity {
                project_id: record,
                directory_id: grant.id,
            };
            assert_eq!(
                db::queries::projects::forget_owned_project(&mut tx, owner.user_id(), &project)
                    .await
                    .unwrap(),
                Some(true)
            );
            tx.commit().await.unwrap();
        } else if label != "denied" {
            allowed.push((Some(record), Some(grant.id), path.display().to_string()));
        }
    }

    let mut cursor = None;
    let mut copies = Vec::new();
    for _ in 0..3 {
        let page = settings
            .list_page_at(
                &owner,
                SkillListingRequest {
                    scope: SkillListingScope::AllProjects,
                    limit: 1,
                    cursor,
                },
                sandbox.locations.clone(),
            )
            .await
            .unwrap();
        assert_eq!(page.entries.len(), 1);
        let entry = page.entries.into_iter().next().unwrap();
        copies.push((
            entry.project_id,
            entry.target.project_directory_id,
            entry.path,
        ));
        cursor = page.next_cursor;
    }
    assert!(cursor.is_none());
    assert_eq!(
        copies.remove(0),
        (None, None, personal.display().to_string())
    );
    copies.sort();
    allowed.sort();
    assert_eq!(copies, allowed);
    let page = settings
        .list_page_at(
            &stranger,
            SkillListingRequest {
                scope: SkillListingScope::AllProjects,
                limit: 10,
                cursor: None,
            },
            sandbox.locations.clone(),
        )
        .await
        .unwrap();
    assert!(page.entries.is_empty() && page.next_cursor.is_none());
}

#[tokio::test]
async fn revoked_session_cannot_remove_or_disable_a_skill() {
    use crate::identity::caller::AuthenticatedCaller;
    use crate::resources::RuntimeResources;
    use crate::storage::installed::DurableStore;
    use kanto_contracts::skills::{SetSkillEnabled, SkillTarget};

    let sandbox = Sandbox::new(false);
    let path = sandbox.skill("data/skills", "review", "My review.");
    let data_dir = &sandbox.locations.data_dir;
    let store = DurableStore::connect_at("sqlite::memory:", data_dir)
        .await
        .unwrap();
    let identity = store.identity().clone();
    identity
        .create_local_owner("owner", "owner", 1)
        .await
        .unwrap();
    let now = crate::storage::unix_timestamp().unwrap() as i64;
    let session = identity.issue_session("owner", now).await.unwrap();
    let resources = RuntimeResources::from_store(store.clone(), data_dir).unwrap();
    let caller = AuthenticatedCaller::from_session(resources, session.token.clone())
        .await
        .unwrap();
    let settings = settings::SkillSettings::new(store.database.clone(), data_dir.clone());

    identity.revoke_session(&session.token).await.unwrap();
    assert!(settings
        .remove(
            &caller,
            SkillTarget {
                name: "review".into(),
                scope: SkillScope::Personal,
                project_directory_id: None,
            },
        )
        .await
        .is_err());
    assert!(path.join("SKILL.md").is_file());
    assert!(settings
        .set_enabled(
            &caller,
            SetSkillEnabled {
                name: "review".into(),
                enabled: false,
            },
        )
        .await
        .is_err());
    assert!(
        crate::storage::db::queries::skills::disabled_skills(&store.database)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn personal_and_project_pages_keep_the_existing_winner() {
    use crate::{identity::Principal, projects::Projects, storage::db};
    use kanto_contracts::skills::{SkillListingRequest, SkillListingScope};

    let sandbox = Sandbox::new(false);
    let fixture = db::test_support::Fixture::canonical().await;
    let database = &fixture.database;
    db::migrations::canonical::migrate(database).await.unwrap();
    db::test_support::seed_user(database, "owner").await;
    let owner = Principal::verified("owner".into(), "admin".into());
    let settings =
        settings::SkillSettings::new(database.clone(), sandbox.locations.data_dir.clone());
    sandbox.skill("data/skills", "review", "My review.");
    sandbox.skill("home/.claude/skills", "review", "Losing personal copy.");
    sandbox.skill("project/.agents/skills", "review", "Project review.");
    sandbox.skill("project/.claude/skills", "review", "Losing project copy.");
    let project = Projects::new(database.clone())
        .register(&owner, sandbox.root.join("project").to_str().unwrap())
        .await
        .unwrap();
    let list = |scope, cursor| {
        settings.list_page_at(
            &owner,
            SkillListingRequest {
                scope,
                limit: 1,
                cursor,
            },
            sandbox.locations.clone(),
        )
    };
    let personal = list(SkillListingScope::Personal, None).await.unwrap();
    assert_eq!(personal.entries[0].description, "My review.");
    assert!(personal.next_cursor.is_none());
    let project = SkillListingScope::Project(project.id);
    let first = list(project.clone(), None).await.unwrap();
    assert_eq!(first.entries[0].target.scope, SkillScope::Project);
    assert_eq!(first.entries[0].description, "Project review.");
    let second = list(project, first.next_cursor).await.unwrap();
    assert_eq!(second.entries[0].target.scope, SkillScope::Personal);
    assert_eq!(second.entries[0].description, "My review.");
    assert!(first.entries[0].precedence < second.entries[0].precedence);
    assert!(second.next_cursor.is_none());
}

#[test]
fn discovery_bounds_descriptions_and_entries_before_prompt_construction() {
    let sandbox = Sandbox::new(true);
    let description = "x".repeat(60 * 1024);
    for index in 0..MAX_DISCOVERED + 4 {
        sandbox.skill(
            "project/.agents/skills",
            &format!("skill-{index:04}"),
            &description,
        );
    }
    let found = discover(&sandbox.locations, SkillScope::Project);
    assert_eq!(found.len(), MAX_DISCOVERED);
    assert!(found
        .iter()
        .all(|skill| skill.description.len() <= MAX_DESCRIPTION));
    let disabled = found.iter().map(|skill| skill.name.clone()).collect();
    let (active, total) = active(&sandbox.locations, &disabled);
    assert!(active.is_empty());
    assert_eq!(total, 0);
}

#[test]
fn finds_skills_in_every_known_folder() {
    let sandbox = Sandbox::new(true);
    sandbox.skill("data/skills", "kanto-own", "Own.");
    sandbox.skill("home/.claude/skills", "claude-one", "Claude.");
    sandbox.skill("home/.agents/skills", "agents-one", "Agents.");
    sandbox.skill("project/.claude/skills", "project-one", "Project.");
    let names = |scope| {
        let mut names: Vec<String> = discover(&sandbox.locations, scope)
            .into_iter()
            .map(|skill| skill.name)
            .collect();
        names.sort();
        names
    };
    assert_eq!(
        names(SkillScope::Personal),
        ["agents-one", "claude-one", "kanto-own"]
    );
    assert_eq!(names(SkillScope::Project), ["project-one"]);
}

#[test]
fn folders_without_a_description_are_not_skills() {
    let sandbox = Sandbox::new(false);
    let folder = sandbox.skill("data/skills", "broken", "x");
    fs::write(folder.join("SKILL.md"), "no frontmatter here").unwrap();
    fs::create_dir_all(sandbox.root.join("data/skills/empty")).unwrap();
    assert!(discover(&sandbox.locations, SkillScope::Personal).is_empty());
    let views = list(&sandbox.locations, &HashSet::new());
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].name, "broken");
}

#[test]
fn project_copy_wins_and_disabled_skills_are_dropped() {
    let sandbox = Sandbox::new(true);
    sandbox.skill("data/skills", "review", "Personal review.");
    sandbox.skill("project/.agents/skills", "review", "Project review.");
    sandbox.skill("data/skills", "deploy", "Deploy.");
    let disabled: HashSet<String> = ["deploy".to_owned()].into();

    let (active, total) = active(&sandbox.locations, &disabled);
    assert_eq!(total, 1);
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].0.description, "Project review.");
    assert_eq!(active[0].0.scope, SkillScope::Project);

    let views = list(&sandbox.locations, &disabled);
    let review = views.iter().find(|view| view.name == "review").unwrap();
    assert_eq!(review.description, "Project review.");
    assert_eq!(
        review
            .copies
            .iter()
            .map(|copy| copy.scope)
            .collect::<Vec<_>>(),
        [SkillScope::Project, SkillScope::Personal]
    );
    let deploy = views.iter().find(|view| view.name == "deploy").unwrap();
    assert!(!deploy.enabled);
    assert!(review.enabled);
}

#[test]
fn the_prompt_names_each_skill_with_its_absolute_path() {
    let sandbox = Sandbox::new(false);
    let folder = sandbox.skill("data/skills", "review", "x");
    fs::write(
        folder.join("SKILL.md"),
        "---\nname: review\ndescription: >\n  Reviews\n  changes.\n---\nBody\n",
    )
    .unwrap();
    let (captured, _) = active(&sandbox.locations, &HashSet::new());
    let skills: Vec<_> = captured.into_iter().map(|(skill, _)| skill).collect();
    let text = prompt(&skills);
    assert!(text.contains("- review: Reviews changes. ("));
    assert!(text.contains(&skills[0].file().display().to_string()));
    assert_eq!(prompt(&[]), "");
}

#[test]
fn only_files_inside_a_listed_skill_folder_are_readable() {
    let sandbox = Sandbox::new(false);
    let folder = sandbox.skill("data/skills", "review", "Reviews.");
    fs::create_dir_all(folder.join("refs")).unwrap();
    fs::write(folder.join("refs/a.md"), "a").unwrap();
    let outside = sandbox.root.join("secret.txt");
    fs::write(&outside, "secret").unwrap();
    let listed = vec![SkillFolder::from_root(&Root::new(&folder).unwrap()).unwrap()];

    let read = |path: &Path| readable_skill_file(&listed, &path.display().to_string());
    assert!(read(&folder.join("SKILL.md")).is_some());
    assert!(read(&folder.join("refs/a.md")).is_some());
    assert!(read(&outside).is_none());
    assert!(read(&folder.join("refs/../../../secret.txt")).is_none());
    assert!(readable_skill_file(&listed, "relative/SKILL.md").is_none());
    assert!(readable_skill_file(&[], &folder.join("SKILL.md").display().to_string()).is_none());

    fs::remove_dir_all(&folder).unwrap();
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("SKILL.md"), "replacement").unwrap();
    assert!(read(&folder.join("SKILL.md")).is_none());
}

#[cfg(unix)]
#[test]
fn a_link_out_of_a_skill_folder_is_not_readable() {
    let sandbox = Sandbox::new(false);
    let folder = sandbox.skill("data/skills", "review", "Reviews.");
    let outside = sandbox.root.join("secret.txt");
    fs::write(&outside, "secret").unwrap();
    std::os::unix::fs::symlink(&outside, folder.join("link.md")).unwrap();
    let listed = vec![SkillFolder::from_root(&Root::new(&folder).unwrap()).unwrap()];
    assert!(readable_skill_file(&listed, &folder.join("link.md").display().to_string()).is_none());
}

#[tokio::test]
async fn multilingual_body_split_at_discovery_limit_is_discovered_previewed_and_installed() {
    let sandbox = Sandbox::new(false);
    let folder = sandbox.skill("source", "multilingual", "Multilingual skill");
    let mut text = "---\nname: multilingual\ndescription: Multilingual skill\n---\n".to_owned();
    text.push_str(&"x".repeat(64 * 1024 - 1 - text.len()));
    text.push_str("語 body\n");
    fs::write(folder.join("SKILL.md"), text).unwrap();
    assert_eq!(
        description(&Root::new(&folder).unwrap()).as_deref(),
        Some("Multilingual skill")
    );
    let source = folder.to_str().unwrap();
    assert_eq!(
        store::preview(&sandbox.locations, source).await.unwrap()[0].name,
        "multilingual"
    );
    store::install(
        &sandbox.locations,
        source,
        "multilingual",
        SkillScope::Personal,
        None,
        || Ok(()),
    )
    .await
    .unwrap();
    assert!(discover(&sandbox.locations, SkillScope::Personal)
        .iter()
        .any(|skill| skill.name == "multilingual"));
}

#[tokio::test]
async fn preview_counts_files_and_scripts_beyond_the_display_limit() {
    let sandbox = Sandbox::new(false);
    let folder = sandbox.skill("source", "large", "Large skill");
    for index in 0..200 {
        fs::write(folder.join(format!("a{index:03}.md")), "text").unwrap();
    }
    fs::create_dir(folder.join("scripts")).unwrap();
    fs::write(folder.join("scripts/run.sh"), "#!/bin/sh\necho hello\n").unwrap();
    let source = folder.to_str().unwrap();
    let previews = store::preview(&sandbox.locations, source).await.unwrap();
    assert_eq!(previews[0].files.len(), 200);
    assert_eq!(previews[0].total_files, 202);
    assert!(previews[0].has_scripts);
    store::install(
        &sandbox.locations,
        source,
        "large",
        SkillScope::Personal,
        None,
        || Ok(()),
    )
    .await
    .unwrap();
    assert!(sandbox
        .locations
        .data_dir
        .join("skills/large/scripts/run.sh")
        .is_file());
}

#[tokio::test]
async fn installs_from_a_folder_with_a_preview_first() {
    let sandbox = Sandbox::new(true);
    let source = sandbox.root.join("pack");
    for name in ["alpha", "beta"] {
        let folder = source.join(name);
        fs::create_dir_all(folder.join("scripts")).unwrap();
        fs::write(
            folder.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: The {name} skill.\n---\nSteps.\n"),
        )
        .unwrap();
        fs::write(folder.join("scripts/run.sh"), "echo hi").unwrap();
    }
    let source = source.display().to_string();

    let previews = store::preview(&sandbox.locations, &source).await.unwrap();
    assert_eq!(previews.len(), 2);
    assert!(previews.iter().all(|preview| preview.has_scripts));
    assert_eq!(previews[0].description, "The alpha skill.");
    assert!(discover(&sandbox.locations, SkillScope::Personal).is_empty());

    store::install(
        &sandbox.locations,
        &source,
        "alpha",
        SkillScope::Project,
        None,
        || Ok(()),
    )
    .await
    .unwrap();
    let installed = discover(&sandbox.locations, SkillScope::Project);
    assert_eq!(installed.len(), 1);
    assert!(installed[0].dir.join("scripts/run.sh").is_file());
    assert!(installed[0]
        .dir
        .starts_with(sandbox.root.join("project/.agents/skills")));
    let view = &list(&sandbox.locations, &HashSet::new())[0];
    assert!(view.copies[0].updatable);

    store::install(
        &sandbox.locations,
        &source,
        "missing",
        SkillScope::Project,
        None,
        || Ok(()),
    )
    .await
    .unwrap_err();
}

#[tokio::test]
async fn project_install_needs_a_project() {
    let sandbox = Sandbox::new(false);
    // This source would fail if fetching ran before the destination check.
    let error = store::install(
        &sandbox.locations,
        "not-an-absolute-source",
        "alpha",
        SkillScope::Project,
        None,
        || Ok(()),
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("Choose a project"));
}

#[tokio::test]
async fn rejects_sources_that_are_not_urls_or_absolute_folders() {
    let sandbox = Sandbox::new(false);
    for source in [
        "relative/dir",
        "http://example.com/x.git",
        "https://a b/c",
        "file:///etc",
    ] {
        store::preview(&sandbox.locations, source)
            .await
            .unwrap_err();
    }
}

#[tokio::test]
async fn copy_move_remove_and_update() {
    let sandbox = Sandbox::new(true);
    let source = sandbox.skill("pack", "alpha", "Alpha v1.");
    let pack = source.parent().unwrap().display().to_string();
    let locations = &sandbox.locations;
    store::install(
        locations,
        &pack,
        "alpha",
        SkillScope::Personal,
        None,
        || Ok(()),
    )
    .await
    .unwrap();

    store::transfer(
        locations,
        "alpha",
        SkillScope::Personal,
        SkillScope::Project,
        false,
        || Ok(()),
    )
    .await
    .unwrap();
    assert_eq!(discover(locations, SkillScope::Personal).len(), 1);
    assert_eq!(discover(locations, SkillScope::Project).len(), 1);
    store::transfer(
        locations,
        "alpha",
        SkillScope::Personal,
        SkillScope::Project,
        false,
        || Ok(()),
    )
    .await
    .unwrap_err();

    store::transfer(
        locations,
        "alpha",
        SkillScope::Project,
        SkillScope::Personal,
        true,
        || Ok(()),
    )
    .await
    .unwrap_err();
    assert_eq!(discover(locations, SkillScope::Project).len(), 1);
    store::remove(locations, "alpha", SkillScope::Project, || Ok(()))
        .await
        .unwrap();
    store::transfer(
        locations,
        "alpha",
        SkillScope::Personal,
        SkillScope::Project,
        true,
        || Ok(()),
    )
    .await
    .unwrap();
    assert!(discover(locations, SkillScope::Personal).is_empty());
    assert_eq!(discover(locations, SkillScope::Project).len(), 1);

    fs::write(
        source.join("SKILL.md"),
        "---\nname: alpha\ndescription: Alpha v2.\n---\n",
    )
    .unwrap();
    store::update(locations, "alpha", SkillScope::Project, || Ok(()))
        .await
        .unwrap();
    let installed = &discover(locations, SkillScope::Project)[0];
    assert_eq!(installed.description, "Alpha v2.");
    fs::remove_file(installed.file()).unwrap();
    assert!(discover(locations, SkillScope::Project).is_empty());
    assert_eq!(
        list(locations, &HashSet::new())[0].description,
        "Cannot read SKILL.md."
    );
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;

        let path = installed
            .dir
            .join(std::ffi::OsStr::from_bytes(b"notes-\xff"));
        match fs::write(path, "notes") {
            Ok(()) => {}
            Err(error) if error.raw_os_error() == Some(rustix::io::Errno::ILSEQ.raw_os_error()) => {
            }
            Err(error) => panic!("Could not write test filename: {error}"),
        }
    }

    store::remove(locations, "alpha", SkillScope::Project, || Ok(()))
        .await
        .unwrap();
    assert!(discover(locations, SkillScope::Project).is_empty());
    assert!(fs::read_dir(installed.dir.parent().unwrap())
        .unwrap()
        .next()
        .is_none());
    store::remove(locations, "alpha", SkillScope::Project, || Ok(()))
        .await
        .unwrap_err();
}

#[cfg(unix)]
#[tokio::test]
async fn move_leaves_the_original_when_a_filename_cannot_be_copied() {
    use std::os::unix::ffi::OsStrExt;

    for (folder, reason) in [
        ("refs", "entries that cannot be moved safely"),
        (".git", "contains a .git folder"),
    ] {
        let sandbox = Sandbox::new(true);
        let skill = sandbox.skill("data/skills", "alpha", "Alpha.");
        let filename = if folder == "refs" {
            std::ffi::OsStr::from_bytes(b"notes-\xff")
        } else {
            std::ffi::OsStr::new("notes")
        };
        let raw = skill.join(folder).join(filename);
        fs::create_dir(raw.parent().unwrap()).unwrap();
        match fs::write(&raw, "notes") {
            Ok(()) => {}
            Err(error)
                if folder == "refs"
                    && error.raw_os_error() == Some(rustix::io::Errno::ILSEQ.raw_os_error()) =>
            {
                continue
            }
            Err(error) => panic!("Could not write test filename: {error}"),
        }

        let error = store::transfer(
            &sandbox.locations,
            "alpha",
            SkillScope::Personal,
            SkillScope::Project,
            true,
            || Ok(()),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains(reason), "{folder}: {error:#}");
        assert_eq!(fs::read_to_string(raw).unwrap(), "notes");
        assert!(skill.join("SKILL.md").is_file());
        assert!(!sandbox.root.join("project/.agents/skills/alpha").exists());
    }
}

#[tokio::test]
async fn update_needs_a_recorded_source() {
    let sandbox = Sandbox::new(false);
    sandbox.skill("data/skills", "hand-made", "Mine.");
    let error = store::update(
        &sandbox.locations,
        "hand-made",
        SkillScope::Personal,
        || Ok(()),
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("nothing to update from"));

    for moving in [false, true] {
        let sandbox = Sandbox::new(true);
        sandbox.skill("data/skills", "hand-made", "Mine.");
        store::transfer(
            &sandbox.locations,
            "hand-made",
            SkillScope::Personal,
            SkillScope::Project,
            moving,
            || Ok(()),
        )
        .await
        .unwrap();
        let installed = sandbox.root.join("project/.agents/skills/hand-made");
        fs::remove_file(installed.join("SKILL.md")).unwrap();
        let views = list(&sandbox.locations, &HashSet::new());
        let project = views[0]
            .copies
            .iter()
            .find(|copy| copy.scope == SkillScope::Project)
            .unwrap();
        assert!(!project.updatable);
        store::remove(&sandbox.locations, "hand-made", SkillScope::Project, || {
            Ok(())
        })
        .await
        .unwrap();
        assert!(!installed.exists());
    }
}

#[tokio::test]
async fn install_leaves_an_existing_skill_alone() {
    let sandbox = Sandbox::new(true);
    let source = sandbox.skill("pack", "alpha", "Alpha v1.");
    let pack = source.parent().unwrap().display().to_string();
    let locations = &sandbox.locations;
    // A hand-made skill in the Claude folder must not be overwritten.
    let mine = sandbox.skill("project/.agents/skills", "alpha", "Mine.");
    fs::write(mine.join("notes.txt"), "keep").unwrap();
    let error = store::install(locations, &pack, "alpha", SkillScope::Project, None, || {
        Ok(())
    })
    .await
    .unwrap_err();
    assert!(error.to_string().contains("already"));
    assert_eq!(fs::read_to_string(mine.join("notes.txt")).unwrap(), "keep");
}

#[tokio::test]
async fn update_replaces_the_skill_where_it_was_found() {
    let sandbox = Sandbox::new(true);
    let source = sandbox.skill("pack", "alpha", "Alpha v1.");
    let pack = source.parent().unwrap().display().to_string();
    let locations = &sandbox.locations;
    let placed = sandbox.skill("project/.claude/skills", "alpha", "Old.");
    fs::write(placed.join(SOURCE_FILE), &pack).unwrap();
    store::update(locations, "alpha", SkillScope::Project, || Ok(()))
        .await
        .unwrap();
    let found = discover(locations, SkillScope::Project);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].dir, placed);
    assert_eq!(found[0].description, "Alpha v1.");
    assert!(!sandbox.root.join("project/.agents/skills/alpha").exists());
}

#[tokio::test]
async fn preview_reads_a_bounded_amount_of_instructions() {
    let sandbox = Sandbox::new(false);
    let folder = sandbox.skill("pack", "big", "Big.");
    let mut text = fs::read_to_string(folder.join("SKILL.md")).unwrap();
    text.push_str(&"x".repeat(100 * 1024));
    fs::write(folder.join("SKILL.md"), text).unwrap();
    let previews = store::preview(&sandbox.locations, &folder.display().to_string())
        .await
        .unwrap();
    assert!(previews[0].instructions.len() <= 8 * 1024);
}

#[cfg(unix)]
#[tokio::test]
async fn a_source_whose_skill_file_is_a_link_is_not_a_skill() {
    let sandbox = Sandbox::new(true);
    let folder = sandbox.root.join("pack/alpha");
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("README.md"),
        "---\nname: alpha\ndescription: Alpha.\n---\n",
    )
    .unwrap();
    std::os::unix::fs::symlink(folder.join("README.md"), folder.join("SKILL.md")).unwrap();
    let source = folder.display().to_string();
    store::preview(&sandbox.locations, &source)
        .await
        .unwrap_err();
    store::install(
        &sandbox.locations,
        &source,
        "alpha",
        SkillScope::Project,
        None,
        || Ok(()),
    )
    .await
    .unwrap_err();
    assert!(discover(&sandbox.locations, SkillScope::Project).is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn a_linked_skills_folder_in_a_source_is_not_followed() {
    let sandbox = Sandbox::new(true);
    sandbox.skill("private", "secret", "Not for sharing.");
    let checkout = sandbox.root.join("pack");
    fs::create_dir_all(&checkout).unwrap();
    std::os::unix::fs::symlink(sandbox.root.join("private"), checkout.join("skills")).unwrap();
    store::preview(&sandbox.locations, &checkout.display().to_string())
        .await
        .unwrap_err();
}

#[cfg(unix)]
#[test]
fn a_linked_skill_folder_is_skipped_but_a_linked_configured_folder_is_used() {
    let sandbox = Sandbox::new(false);
    sandbox.skill("dotfiles/skills", "real-one", "Real.");
    sandbox.skill("elsewhere", "hidden", "Hidden.");
    // The person's own skills folder may be a link to their dotfiles.
    fs::create_dir_all(sandbox.root.join("home/.claude")).unwrap();
    std::os::unix::fs::symlink(
        sandbox.root.join("dotfiles/skills"),
        sandbox.root.join("home/.claude/skills"),
    )
    .unwrap();
    // A skill folder inside it that is a link is not followed.
    std::os::unix::fs::symlink(
        sandbox.root.join("elsewhere/hidden"),
        sandbox.root.join("dotfiles/skills/hidden"),
    )
    .unwrap();
    let names: Vec<String> = discover(&sandbox.locations, SkillScope::Personal)
        .into_iter()
        .map(|skill| skill.name)
        .collect();
    assert_eq!(names, ["real-one"]);
}

#[cfg(unix)]
#[test]
fn a_folder_swapped_for_a_link_after_it_was_opened_is_not_followed() {
    let sandbox = Sandbox::new(false);
    let folder = sandbox.skill("skills", "own-notes", "Notes.");
    fs::create_dir_all(folder.join("inner")).unwrap();
    fs::write(folder.join("inner/a.md"), "inside").unwrap();
    let root = files::Root::new(&sandbox.root.join("skills")).unwrap();
    let outside = sandbox.root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("a.md"), "outside").unwrap();
    // The root is held by descriptor: moving it and leaving a link at its old
    // path does not change what it reads.
    fs::rename(sandbox.root.join("skills"), sandbox.root.join("moved")).unwrap();
    std::os::unix::fs::symlink(&outside, sandbox.root.join("skills")).unwrap();
    let mut text = String::new();
    std::io::Read::read_to_string(&mut root.open("own-notes/inner/a.md").unwrap(), &mut text)
        .unwrap();
    assert_eq!(text, "inside");
    // A folder below the root replaced by a link is refused at every level.
    fs::remove_dir_all(sandbox.root.join("moved/own-notes/inner")).unwrap();
    std::os::unix::fs::symlink(&outside, sandbox.root.join("moved/own-notes/inner")).unwrap();
    assert!(root.open("own-notes/inner/a.md").is_err());
    assert_eq!(root.state("own-notes/inner"), files::Entry::Link);
    assert_eq!(root.state("own-notes/inner/a.md"), files::Entry::Missing);
    assert!(root.child("own-notes/inner").is_none());
    assert_eq!(root.child("own-notes").unwrap().list().skipped_links, 1);
}
