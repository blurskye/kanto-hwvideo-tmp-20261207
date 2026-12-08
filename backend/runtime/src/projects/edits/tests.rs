use super::*;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};

struct Project(PathBuf, Directory);
impl Project {
    fn new() -> Self {
        let path = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kanto-edits-{:032x}", rand::random::<u128>()));
        std::fs::create_dir(&path).unwrap();
        let (dev, ino) = Directory::identity(path.to_str().unwrap()).unwrap();
        let dir = Directory::open(path.to_str().unwrap(), &dev, &ino).unwrap();
        Self(path, dir)
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
fn patch(body: &str) -> EditFiles {
    EditFiles {
        patch: format!("*** Begin Patch\n{body}*** End Patch\n"),
    }
}
fn update(path: &str, old: &str, new: &str) -> String {
    format!("*** Update File: {path}\n-{old}\n+{new}\n")
}

#[test]
fn files_created_above_the_read_preview_limit_remain_editable() {
    let p = Project::new();
    let content = "a line of text\n".repeat(22_000);
    let added = content
        .lines()
        .map(|line| format!("+{line}\n"))
        .collect::<String>();
    for body in [
        format!("*** Add File: large\n{added}"),
        update("large", "a line of text", "changed line"),
        format!("*** Add File: large\n{added}"),
        "*** Update File: large\n*** Move to: moved\n@@\n-a line of text\n+changed again\n".into(),
        "*** Delete File: moved\n".into(),
    ] {
        let result = p.1.edit_files(&patch(&body)).unwrap();
        assert!(result.ok(), "{}", result.summary());
    }
    assert!(!p.0.join("large").exists());
    assert!(!p.0.join("moved").exists());
}

#[test]
fn deleting_an_empty_marker_preserves_its_existence_in_the_change_record() {
    let p = Project::new();
    p.1.write(".nojekyll", "").unwrap();
    let result =
        p.1.edit_files(&patch("*** Delete File: .nojekyll\n"))
            .unwrap();
    assert!(result.ok(), "{}", result.summary());
    assert!(!p.0.join(".nojekyll").exists());
    let file = &result.applied[0];
    assert_eq!(file.kind, FileChangeKind::Deleted);
    assert_eq!(file.before, "");
    assert_eq!(file.after, "");
    let stored = serde_json::to_string(file).unwrap();
    assert_eq!(
        serde_json::from_str::<FileChange>(&stored).unwrap().kind,
        FileChangeKind::Deleted
    );
    let _lease = p.1.mutation_lease().unwrap();
    let created = p.1.write_file_locked(".nojekyll", String::new()).unwrap();
    assert!(created.ok(), "{}", created.summary());
    assert_eq!(created.applied[0].kind, FileChangeKind::Created);
}

#[test]
fn deleted_paths_are_distinct_from_surviving_empty_files() {
    let p = Project::new();
    p.1.write("deleted.rs", "fn gone() {}\n").unwrap();
    p.1.write("empty.rs", "fn gone() {}\n").unwrap();
    let result =
        p.1.edit_files(&patch(
            "*** Delete File: deleted.rs\n*** Update File: empty.rs\n-fn gone() {}\n",
        ))
        .unwrap();
    assert!(result.ok(), "{}", result.summary());
    assert_eq!(result.deleted, ["deleted.rs"]);
    assert_eq!(p.1.read("empty.rs").unwrap(), "");
    assert_eq!(result.applied.len(), 2);
    assert!(result.applied.iter().all(|file| file.after.is_empty()));
}

#[test]
fn patches_keep_unicode_permissions_and_each_lines_ending() {
    let p = Project::new();
    p.1.write("a", "  α\r\nβ\n\n").unwrap();
    p.1.write("b", "left\nmiddle\nright").unwrap();
    std::fs::set_permissions(p.0.join("a"), std::fs::Permissions::from_mode(0o750)).unwrap();
    let result =
        p.1.edit_files(&patch(&format!(
            "{}{}",
            update("a", "  α", "  🐎"),
            "*** Update File: b\n@@\n-left\n middle\n-right\n+right!\n"
        )))
        .unwrap();
    assert!(result.ok(), "{}", result.summary());
    assert_eq!(p.1.read("a").unwrap(), "  🐎\r\nβ\n\n");
    assert_eq!(p.1.read("b").unwrap(), "middle\nright!");
    assert_eq!(result.applied[0].before, "  α\r\nβ\n\n");
    assert_eq!(
        std::fs::metadata(p.0.join("a"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o750
    );
    assert!(
        result
            .summary()
            .contains("Updated b:\n1: middle\n2: right!"),
        "{}",
        result.summary()
    );
}

#[test]
fn moving_and_editing_an_executable_preserves_its_mode() {
    let p = Project::new();
    p.1.write("old.sh", "#!/bin/sh\necho old\n").unwrap();
    std::fs::set_permissions(p.0.join("old.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let result =
        p.1.edit_files(&patch(
            "*** Update File: old.sh\n*** Move to: new.sh\n@@\n #!/bin/sh\n-echo old\n+echo new\n",
        ))
        .unwrap();
    assert!(result.ok(), "{}", result.summary());
    assert_eq!(p.1.read("new.sh").unwrap(), "#!/bin/sh\necho new\n");
    assert!(!p.0.join("old.sh").exists());
    assert_eq!(
        std::fs::metadata(p.0.join("new.sh"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o755
    );
}

#[test]
fn update_context_cannot_delete_another_file() {
    let p = Project::new();
    p.1.write("README.md", "before\n*** Delete File: notes.txt\n")
        .unwrap();
    p.1.write("notes.txt", "keep me\n").unwrap();
    let result =
        p.1.edit_files(&patch(
            "*** Update File: README.md\n@@\n-before\n+after\n *** Delete File: notes.txt\n",
        ))
        .unwrap();
    assert!(result.ok(), "{}", result.summary());
    assert_eq!(result.applied.len(), 1);
    assert_eq!(
        p.1.read("README.md").unwrap(),
        "after\n*** Delete File: notes.txt\n"
    );
    assert_eq!(p.1.read("notes.txt").unwrap(), "keep me\n");
}

#[test]
fn one_patch_creates_moves_and_deletes_files() {
    let p = Project::new();
    p.1.write("old.py", "import os\nprint(1)\n").unwrap();
    p.1.write("gone.txt", "bye\n").unwrap();
    let result = p
        .1
        .edit_files(&patch(
            "*** Add File: docs/new.md\n+# New\n*** Update File: old.py\n*** Move to: pkg/new.py\n@@\n-import os\n+import sys\n*** Delete File: gone.txt\n",
        ))
        .unwrap();
    assert!(result.ok(), "{}", result.summary());
    assert_eq!(p.1.read("docs/new.md").unwrap(), "# New\n");
    assert_eq!(p.1.read("pkg/new.py").unwrap(), "import sys\nprint(1)\n");
    assert!(!p.0.join("old.py").exists());
    assert!(!p.0.join("gone.txt").exists());
    let summary = result.summary();
    for line in [
        "Created docs/new.md",
        "Moved old.py to pkg/new.py",
        "Deleted gone.txt",
    ] {
        assert!(summary.contains(line), "{summary}");
    }
    // A later section sees the earlier one's result.
    let result =
        p.1.edit_files(&patch(&format!(
            "{}{}",
            update("pkg/new.py", "import sys", "import re"),
            update("pkg/new.py", "import re", "import json")
        )))
        .unwrap();
    assert!(result.ok());
    assert_eq!(p.1.read("pkg/new.py").unwrap(), "import json\nprint(1)\n");
}

#[test]
fn whole_patch_preflight_prevents_writes_on_later_failure_or_unsafe_path() {
    let p = Project::new();
    p.1.write("a", "old\n").unwrap();
    symlink("/", p.0.join("escape")).unwrap();
    std::fs::write(p.0.join("binary"), [0xff]).unwrap();
    for second in [
        update("a", "not in the file", "x"),
        update("../outside", "x", "y"),
        update("/etc/passwd", "x", "y"),
        update("escape/etc/passwd", "x", "y"),
        update("missing", "x", "y"),
        update("binary", "x", "y"),
        "*** Delete File: missing\n".to_owned(),
        "*** Update File: a\n@@ missing anchor\n+insertion\n".to_owned(),
        "*** Update File: a\n@@ new\n-new\n+wrong location\n".to_owned(),
        "*** Add File: escape/planted\n+x\n".to_owned(),
        "*** Add File: n\n+x\n*** Add File: n/inner\n+y\n".to_owned(),
        "*** Update File: a\n*** Move to: b\n*** Add File: ./a\n+replacement\n".to_owned(),
    ] {
        let error =
            p.1.edit_files(&patch(&format!("{}{second}", update("a", "old", "new"))))
                .unwrap_err();
        assert!(
            format!("{error:#}").contains("Nothing was changed"),
            "{error:#}"
        );
        assert_eq!(p.1.read("a").unwrap(), "old\n");
    }
}

#[test]
fn file_tools_refuse_git_metadata_before_any_patch_write() {
    let p = Project::new();
    p.1.write("a", "old\n").unwrap();
    for path in [
        ".git/config",
        "./.git/config",
        "nested/.git/config",
        ".GIT/hooks/pre-commit",
        ".git",
    ] {
        let error = p.1.write(path, "filter command").unwrap_err();
        assert!(error.to_string().contains(".git metadata"), "{error}");
    }
    assert!(!p.0.join(".git").exists());
    assert!(!p.0.join("nested").exists());
    std::fs::create_dir(p.0.join(".git")).unwrap();
    std::fs::write(p.0.join(".git/config"), "old\n").unwrap();
    for second in [
        update(".git/config", "old", "filter command"),
        "*** Add File: .git/hooks/pre-commit\n+evil\n".to_owned(),
        "*** Delete File: .git/config\n".to_owned(),
    ] {
        assert!(p
            .1
            .edit_files(&patch(&format!("{}{second}", update("a", "old", "new"))))
            .is_err());
    }
    assert_eq!(p.1.read("a").unwrap(), "old\n");
    assert_eq!(p.1.read(".git/config").unwrap(), "old\n");
    {
        let _lease = p.1.mutation_lease().unwrap();
        assert!(p
            .1
            .write_file_locked(".git/config", "filter command".into())
            .is_err());
    }
    p.1.write(".gitignore", "target/\n").unwrap();
}

#[test]
fn late_conflict_retains_applied_files_and_skips_remaining_without_rollback() {
    let p = Project::new();
    for name in ["a", "b", "c"] {
        p.1.write(name, "old\n").unwrap();
    }
    let input = patch(
        &["a", "b", "c"]
            .map(|path| update(path, "old", "new"))
            .concat(),
    );
    let _lease = p.1.mutation_lease().unwrap();
    let prepared = p.1.prepare_patch(&input).unwrap();
    std::fs::write(p.0.join("b"), "external edit").unwrap();
    let result = p.1.publish(prepared);
    assert!(!result.ok());
    assert_eq!(result.applied.len(), 1);
    assert_eq!(result.applied[0].path, "a");
    assert_eq!(result.failed_path.as_deref(), Some("b"));
    assert_eq!(result.skipped, ["c"]);
    assert_eq!(p.1.read("a").unwrap(), "new\n");
    assert_eq!(p.1.read("b").unwrap(), "external edit");
    assert_eq!(p.1.read("c").unwrap(), "old\n");
    assert!(
        result.summary().contains("Failed at b"),
        "{}",
        result.summary()
    );
    assert!(!p.0.read_dir().unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".kanto-write-")
    }));
}

#[test]
fn move_preserves_distinct_hardlink_entries() {
    for hunk in ["", "@@\n-old\n+new\n"] {
        let p = Project::new();
        p.1.write("source", "old\n").unwrap();
        std::fs::hard_link(p.0.join("source"), p.0.join("target")).unwrap();
        std::fs::hard_link(p.0.join("source"), p.0.join("other")).unwrap();
        let input = patch(&format!(
            "*** Update File: source\n*** Move to: target\n{hunk}"
        ));
        let result = p.1.edit_files(&input).unwrap();
        assert!(result.ok(), "{}", result.summary());
        assert!(!p.0.join("source").exists());
        assert_eq!(p.1.read("other").unwrap(), "old\n");
        let target_ino = std::fs::metadata(p.0.join("target")).unwrap().ino();
        let other_ino = std::fs::metadata(p.0.join("other")).unwrap().ino();
        if hunk.is_empty() {
            assert_eq!(p.1.read("target").unwrap(), "old\n");
            assert_eq!(target_ino, other_ino);
        } else {
            assert_eq!(p.1.read("target").unwrap(), "new\n");
            assert_ne!(target_ino, other_ino);
        }
    }
}

#[test]
fn move_preflight_rejects_case_aliases_on_case_insensitive_filesystems() {
    let p = Project::new();
    p.1.write("target", "old\n").unwrap();
    if !p.0.join("TARGET").exists() {
        return;
    }
    p.1.write("first", "old\n").unwrap();
    p.1.write("second", "new\n").unwrap();
    for body in [
        "*** Update File: target\n*** Move to: TARGET\n",
        "*** Update File: first\n*** Move to: target\n*** Update File: second\n*** Move to: TARGET\n",
        "*** Update File: first\n*** Move to: target\n*** Delete File: TARGET\n",
    ] {
        let error = p.1.edit_files(&patch(body)).unwrap_err();
        assert!(
            format!("{error:#}").contains("alias the same entry"),
            "{error:#}"
        );
        assert_eq!(p.1.read("first").unwrap(), "old\n");
        assert_eq!(p.1.read("second").unwrap(), "new\n");
        assert_eq!(p.1.read("target").unwrap(), "old\n");
    }
}

#[test]
fn late_conflict_preserves_add_and_move_targets() {
    for (body, target_before) in [
        ("*** Add File: target\n+new\n", None),
        (
            "*** Update File: source\n*** Move to: target\n-old\n+new\n",
            None,
        ),
        (
            "*** Update File: source\n*** Move to: target\n",
            Some("old\n"),
        ),
    ] {
        let p = Project::new();
        p.1.write("source", "old\n").unwrap();
        if let Some(target_before) = target_before {
            p.1.write("target", target_before).unwrap();
        }
        let _lease = p.1.mutation_lease().unwrap();
        let prepared = p.1.prepare_patch(&patch(body)).unwrap();
        std::fs::write(p.0.join("target"), "external edit").unwrap();
        let result = p.1.publish(prepared);
        assert!(!result.ok());
        assert_eq!(result.failed_path.as_deref(), Some("target"));
        assert!(result
            .error
            .unwrap()
            .contains("File changed before publication"));
        assert!(result.applied.is_empty());
        assert_eq!(p.1.read("target").unwrap(), "external edit");
        assert_eq!(p.1.read("source").unwrap(), "old\n");
        assert!(!p.0.read_dir().unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".kanto-write-")));
    }
}

#[test]
fn project_lease_serializes_writes_edits_and_independently_opened_handles() {
    let p = Project::new();
    p.1.write("a", "old\n").unwrap();
    let (dev, ino) = Directory::identity(p.0.to_str().unwrap()).unwrap();
    let other = Directory::open(p.0.to_str().unwrap(), &dev, &ino).unwrap();
    assert!(p.1.same_directory(&other).unwrap());
    let lease = p.1.mutation_lease().unwrap();
    assert!(other.mutation_lease().is_err());
    assert!(p.1.write("a", "lost").is_err());
    assert!(other.write("a", "lost").is_err());
    let input = patch(&update("a", "old", "new"));
    assert!(p.1.edit_files(&input).is_err());
    drop(lease);
    assert!(p.1.edit_files(&input).unwrap().ok());
}

#[test]
fn truncated_add_leaves_the_existing_file_intact() {
    let p = Project::new();
    p.1.write("file", "keep me\n").unwrap();
    let truncated = EditFiles {
        patch: "*** Begin Patch\n*** Add File: file".into(),
    };
    assert!(p.1.edit_files(&truncated).is_err());
    assert_eq!(p.1.read("file").unwrap(), "keep me\n");

    let result = p.1.edit_files(&patch("*** Add File: file\n")).unwrap();
    assert!(result.ok(), "{}", result.summary());
    assert_eq!(p.1.read("file").unwrap(), "");
}

#[test]
fn rejects_unknown_fields_empty_and_oversized_inputs_without_mutation() {
    let p = Project::new();
    p.1.write("a", "old\n").unwrap();
    assert!(
        serde_json::from_value::<EditFiles>(json!({"patch":"x","principal":"someone"})).is_err()
    );
    assert!(serde_json::from_value::<EditFiles>(json!({"files":[]})).is_err());
    for input in [
        EditFiles {
            patch: String::new(),
        },
        patch("*** Update File: a\n"),
        patch(&update("a", "old", &"x".repeat(512 * 1024))),
    ] {
        assert!(p.1.edit_files(&input).is_err());
    }
    assert_eq!(p.1.read("a").unwrap(), "old\n");
}
