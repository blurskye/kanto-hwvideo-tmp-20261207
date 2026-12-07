//! "Format files after agent edits" through the real dispatcher, with the rustfmt the toolchain
//! ships.
use super::*;

async fn project_with_access(on: bool, access: AccessScope) -> TestProject {
    let mut project = TestProject::unaccepted().await;
    let mut draft =
        crate::configuration::service::load(&project.fixture.database, project.caller.principal())
            .await
            .unwrap();
    draft.preferences.editor.format_after_edits = on;
    crate::configuration::service::save_verified(&project.resources, &project.caller, draft)
        .await
        .unwrap();
    accepted_fixture::consent(&project.resources, &project.caller, 3, 40, 60).await;
    project.accept("format-run", access).await;
    project
}

async fn project(on: bool) -> TestProject {
    project_with_access(on, AccessScope::FullAccess).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auto_review_reports_skipped_formatting_when_the_reviewer_cannot_allow_it() {
    let project = project_with_access(true, AccessScope::AutoReview).await;
    std::fs::write(
        project.fixture.root.join("project/lib.rs"),
        "fn main() {}\n",
    )
    .unwrap();
    let source = "fn  main( ){}\n";
    let written = project
        .dispatch_call(
            false,
            ToolCall {
                id: "format-write".into(),
                name: "file_write".into(),
                arguments: json!({"path": "lib.rs", "content": source}),
            },
            None,
        )
        .await
        .unwrap();
    assert!(written.ok, "{}", written.output);
    assert!(
        written.output.starts_with(
            "wrote 1 lines to lib.rs\n\nNot formatted lib.rs: review blocked the formatter:"
        ),
        "{}",
        written.output
    );
    assert_eq!(read(&project, "lib.rs"), source);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn read_only_edits_do_not_launch_formatters() {
    let project = project_with_access(true, AccessScope::ReadOnly).await;
    let source = "fn  main( ){}\n";
    std::fs::write(project.fixture.root.join("project/lib.rs"), source).unwrap();
    let result = super::super::format::after_edit(
        &project.fixture.database,
        &project.fixture.root,
        &project.handles,
        &project.credentials,
        &project.request,
        project.request.chat_id,
        &project.run,
        vec![("lib.rs".into(), source.into())],
        ProjectToolResult {
            ok: true,
            output: "Edited lib.rs".into(),
            sources: None,
            project_details: None,
        },
    )
    .await;
    assert_eq!(result.output, "Edited lib.rs");
    assert_eq!(read(&project, "lib.rs"), source);
}

async fn add_file(project: &TestProject, path: &str, content: &str) -> ProjectToolResult {
    let lines: String = content.lines().map(|line| format!("+{line}\n")).collect();
    let call = ToolCall {
        id: format!("format-{path}-{}", content.len()),
        name: "file_patch".into(),
        arguments: json!({"patch": format!("*** Begin Patch\n*** Add File: {path}\n{lines}*** End Patch")}),
    };
    project.dispatch_call(false, call, None).await.unwrap()
}

fn read(project: &TestProject, path: &str) -> String {
    std::fs::read_to_string(project.fixture.root.join("project").join(path)).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deleted_and_moved_sources_are_not_sent_to_formatters() {
    let project = project(true).await;
    let root = project.fixture.root.join("project");
    std::fs::write(root.join("deleted.rs"), "fn deleted() {}\n").unwrap();
    std::fs::write(root.join("moved.py"), "x = 1\n").unwrap();
    let result = project.dispatch_call(false, ToolCall {
        id: "delete-and-move".into(),
        name: "file_patch".into(),
        arguments: json!({"patch":"*** Begin Patch\n*** Delete File: deleted.rs\n*** Update File: moved.py\n*** Move to: moved.txt\n-x = 1\n+x = 2\n*** End Patch"}),
    }, None).await.unwrap();
    assert!(result.ok, "{}", result.output);
    assert!(
        !result.output.contains("Not formatted"),
        "{}",
        result.output
    );
    assert!(!root.join("deleted.rs").exists());
    assert!(!root.join("moved.py").exists());
    assert_eq!(read(&project, "moved.txt"), "x = 2\n");
    let Some(ProjectToolDetails::FileEdits { files, .. }) = result.project_details else {
        panic!("missing applied diffs");
    };
    assert_eq!(files.len(), 3, "deleted paths must still appear in diffs");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires real rustfmt commands in a non-root user-systemd session"]
async fn edited_files_are_formatted_and_a_failure_keeps_the_edit() {
    let project = project(true).await;
    let written = add_file(&project, "lib.rs", "fn  main( ){}\n").await;
    assert!(written.ok, "{}", written.output);
    assert!(
        written.output.contains("Formatted lib.rs with rustfmt."),
        "{}",
        written.output
    );
    assert_eq!(read(&project, "lib.rs"), "fn main() {}\n");
    let Some(ProjectToolDetails::FileEdits { files, .. }) = &written.project_details else {
        panic!("missing applied diff");
    };
    assert_eq!(files[0].after, "fn main() {}\n");

    let broken = add_file(&project, "lib.rs", "fn main( {\n").await;
    assert!(broken.ok, "{}", broken.output);
    assert!(
        broken
            .output
            .contains("Not formatted lib.rs: rustfmt failed"),
        "{}",
        broken.output
    );
    assert_eq!(read(&project, "lib.rs"), "fn main( {\n");

    // A file type without a formatter is written as given, with nothing added.
    let notes = add_file(&project, "notes.txt", "a  b\n").await;
    assert_eq!(notes.output, "Created notes.txt:\n1: a  b");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn with_the_setting_off_edits_are_left_as_written() {
    let project = project(false).await;
    let written = add_file(&project, "lib.rs", "fn  main( ){}\n").await;
    assert!(written.ok, "{}", written.output);
    assert!(!written.output.contains("ormatted"), "{}", written.output);
    assert_eq!(read(&project, "lib.rs"), "fn  main( ){}\n");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn formatting_preserves_a_newer_edit() {
    for access in [AccessScope::WorkspaceWrite, AccessScope::FullAccess] {
        let project = project_with_access(true, access).await;
        let newer = "fn  user_edit( ){}\n";
        std::fs::write(project.fixture.root.join("project/lib.rs"), newer).unwrap();
        let result = lease::scope(
            Some((project.id.clone(), Arc::clone(&project.directory))),
            async {
                Ok::<_, anyhow::Error>(
                    super::super::format::after_edit(
                        &project.fixture.database,
                        &project.fixture.root,
                        &project.handles,
                        &project.credentials,
                        &project.request,
                        project.request.chat_id,
                        &project.run,
                        vec![("lib.rs".into(), "fn  agent_edit( ){}\n".into())],
                        ProjectToolResult {
                            ok: true,
                            output: "Edited lib.rs".into(),
                            sources: None,
                            project_details: None,
                        },
                    )
                    .await,
                )
            },
        )
        .await
        .unwrap();
        assert!(result.ok);
        assert!(
            result
                .output
                .contains("the file changed after the agent's edit"),
            "{}",
            result.output
        );
        assert_eq!(read(&project, "lib.rs"), newer);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires real rustfmt commands in a non-root user-systemd session"]
async fn rustfmt_respects_package_and_formatter_editions() {
    let project = project(true).await;
    let root = project.fixture.root.join("project");
    for (edition, source) in [
        ("2015", "fn  async( ){}\n"),
        ("2021", "async fn  work( ){}\n"),
        (
            "2024",
            "fn  main( ) { if let Some(x) = Some(1) && x > 0 { } }\n",
        ),
    ] {
        std::fs::write(
            root.join("Cargo.toml"),
            format!("[package]\nname = 'test'\nversion = '0.1.0'\nedition = '{edition}'\n"),
        )
        .unwrap();
        let result = add_file(&project, "lib.rs", source).await;
        assert!(
            result.ok && result.output.contains("Formatted lib.rs"),
            "{}",
            result.output
        );
        assert_ne!(read(&project, "lib.rs"), source);
    }
    std::fs::write(root.join("rustfmt.toml"), "edition = '2015'\n").unwrap();
    let result = add_file(&project, "lib.rs", "fn  async( ){}\n").await;
    assert!(
        result.output.contains("Formatted lib.rs"),
        "{}",
        result.output
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires real rustfmt commands in a non-root user-systemd session"]
async fn edits_larger_than_the_diff_preview_are_also_formatted() {
    let project = project(true).await;
    let input = format!("//{}\nfn  old( ){{}}\n", "x".repeat(300 * 1024));
    std::fs::write(project.fixture.root.join("project/large.rs"), input).unwrap();
    let written = project.dispatch_call(false, ToolCall {
        id: "large-edit".into(), name: "file_patch".into(),
        arguments: json!({"patch":"*** Begin Patch\n*** Update File: large.rs\n-fn  old( ){}\n+fn  main( ){}\n*** End Patch"}),
    }, None).await.unwrap();
    assert!(matches!(
        written.project_details,
        Some(ProjectToolDetails::FileEdits {
            omitted_files: 1,
            ..
        })
    ));
    assert!(written.ok, "{}", written.output);
    assert!(
        written.output.contains("Formatted large.rs with rustfmt."),
        "{}",
        written.output
    );
    assert!(read(&project, "large.rs").ends_with("fn main() {}\n"));
}
