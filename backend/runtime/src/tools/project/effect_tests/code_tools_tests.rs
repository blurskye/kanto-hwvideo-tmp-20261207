//! The Code tools setting through the real dispatcher, with the disposable fake
//! language server of the editor tests standing in for a real one.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A project with the fake server registered for `.rs` files and the saved
/// setting as given. `flags` choose what the fake server can do.
async fn project(code_tools: bool, flags: &[&str], scope: AccessScope) -> TestProject {
    project_allowing(code_tools, flags, scope, None).await
}
/// Like `project`, with the lsp tool limited to one path when `only` is given.
async fn project_allowing(
    code_tools: bool,
    flags: &[&str],
    scope: AccessScope,
    only: Option<&str>,
) -> TestProject {
    let mut project = TestProject::unaccepted().await;
    let mut draft =
        crate::configuration::service::load(&project.fixture.database, project.caller.principal())
            .await
            .unwrap();
    draft.preferences.editor.code_tools = code_tools;
    crate::configuration::service::save_verified(&project.resources, &project.caller, draft)
        .await
        .unwrap();
    accepted_fixture::consent(&project.resources, &project.caller, 3, 40, 60).await;

    let root = &project.fixture.root;
    crate::projects::language::fixture_server::register(root, flags);
    let service = crate::projects::language::LanguageService::new(
        "code-tools-runtime".into(),
        project.fixture.database.clone(),
        root.clone(),
        project.handles.lifecycle.clone(),
    );
    assert!(project.handles.language.set(Arc::new(service)).is_ok());
    if let Some(path) = only {
        use kanto_contracts::tools::policy::*;
        crate::policy::settings::ToolPolicies::new(project.fixture.database.clone())
            .save(
                &project.caller,
                SaveToolPolicy {
                    expected_revision: 0,
                    policy: ToolPolicy {
                        internet: true,
                        rules: vec![ToolRule {
                            tool: "lsp".into(),
                            approval: ToolApproval::Default,
                            previous_approval: None,
                            projects: None,
                            paths: Some(vec![path.into()]),
                            programs: None,
                            hosts: None,
                        }],
                    },
                },
            )
            .await
            .unwrap();
    }
    project.accept("code-run", scope).await;
    project
}

fn write(project: &TestProject, path: &str, text: &str) {
    std::fs::write(project.fixture.root.join("project").join(path), text).unwrap();
}
fn read(project: &TestProject, path: &str) -> String {
    std::fs::read_to_string(project.fixture.root.join("project").join(path)).unwrap()
}

async fn call(project: &TestProject, name: &str, arguments: Value) -> ProjectToolResult {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let call = ToolCall {
        id: format!("code-{}", NEXT.fetch_add(1, Ordering::Relaxed)),
        name: name.into(),
        arguments,
    };
    project.dispatch_call(false, call, None).await.unwrap()
}
async fn lsp(
    project: &TestProject,
    operation: &str,
    path: &str,
    line: u32,
    column: u32,
) -> ProjectToolResult {
    call(
        project,
        "lsp",
        json!({"operation":operation,"path":path,"line":line,"column":column}),
    )
    .await
}
async fn rename(project: &TestProject, path: &str, new_name: &str) -> ProjectToolResult {
    call(
        project,
        "lsp",
        json!({"operation":"rename","path":path,"line":1,"column":1,"new_name":new_name}),
    )
    .await
}
async fn edit(project: &TestProject, path: &str, old: &str, new: &str) -> ProjectToolResult {
    call(
        project,
        "file_patch",
        json!({"patch": format!("*** Begin Patch\n*** Update File: {path}\n-{old}\n+{new}\n*** End Patch")}),
    )
    .await
}
async fn declares_lsp(project: &TestProject) -> bool {
    crate::tools::registry::declared_tools(
        &project.fixture.database,
        &project.credentials,
        &project.handles.provider_operations,
        &project.request,
    )
    .await
    .unwrap()
    .all()
    .iter()
    .any(|tool| tool.name == "lsp")
}
async fn finish(project: TestProject) {
    project
        .handles
        .language
        .get()
        .unwrap()
        .shutdown()
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn with_the_setting_off_there_is_no_tool_and_no_diagnostics() {
    let project = project(false, &["--pull", "--definitions"], AccessScope::FullAccess).await;
    assert!(!declares_lsp(&project).await);
    write(&project, "a.rs", "hello\n");
    let refused = lsp(&project, "definition", "a.rs", 1, 1).await;
    assert!(
        !refused.ok && refused.output.contains("Code tools are off"),
        "{}",
        refused.output
    );

    let edited = edit(&project, "a.rs", "hello", "broken").await;
    assert!(edited.ok, "{}", edited.output);
    assert!(
        !edited.output.contains("Errors and warnings"),
        "{}",
        edited.output
    );
    let written = call(
        &project,
        "file_write",
        json!({"path":"a.rs","content":"again\n"}),
    )
    .await;
    assert!(written.ok, "{}", written.output);
    assert_eq!(read(&project, "a.rs"), "again\n");
    assert_eq!(written.output, "wrote 1 lines to a.rs");
    finish(project).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn edits_and_writes_report_the_files_errors_and_warnings() {
    let project = project(true, &["--pull"], AccessScope::FullAccess).await;
    assert!(declares_lsp(&project).await);
    write(&project, "a.rs", "hello\n");
    let edited = edit(&project, "a.rs", "hello", "broken").await;
    assert!(edited.ok);
    assert!(
        edited
            .output
            .ends_with("Errors and warnings:\na.rs:1:1 warning: broken [fixture 42]"),
        "{}",
        edited.output
    );
    // The open document follows the file on disk.
    let written = call(
        &project,
        "file_write",
        json!({"path":"a.rs","content":"second\n"}),
    )
    .await;
    assert!(written.ok, "{}", written.output);
    assert_eq!(read(&project, "a.rs"), "second\n");
    assert_eq!(
        written.output,
        "wrote 1 lines to a.rs\n\nErrors and warnings:\na.rs:1:1 warning: second [fixture 42]"
    );
    // A clean file, a file no server handles and a server that gives nothing add nothing.
    // The fixture reports nothing for an exact "EMPTY" document.
    write(&project, "a.rs", "hello");
    let clean = edit(&project, "a.rs", "hello", "EMPTY").await;
    assert_eq!(clean.output, "Updated a.rs:\n1: EMPTY");
    let other = call(
        &project,
        "file_patch",
        json!({"patch":"*** Begin Patch\n*** Add File: notes.txt\n+x\n*** End Patch"}),
    )
    .await;
    assert_eq!(other.output, "Created notes.txt:\n1: x");
    finish(project).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn repeated_patch_sections_check_only_published_final_files_once() {
    let project = project(true, &["--pull"], AccessScope::FullAccess).await;
    let edited = call(
        &project,
        "file_patch",
        json!({"patch":"*** Begin Patch\n*** Add File: a.rs\n+first\n*** Update File: a.rs\n-first\n+broken\n*** Update File: a.rs\n-broken\n+final\n*** Add File: transient.rs\n+temporary\n*** Delete File: transient.rs\n*** End Patch"}),
    )
    .await;
    assert!(edited.ok, "{}", edited.output);
    assert_eq!(read(&project, "a.rs"), "final\n");
    assert_eq!(
        edited
            .output
            .matches("a.rs:1:1 warning: final [fixture 42]")
            .count(),
        1,
        "{}",
        edited.output
    );
    assert!(!edited.output.contains("transient.rs:1:1 warning"));

    let unchanged = edit(&project, "a.rs", "final", "final").await;
    assert!(unchanged.ok, "{}", unchanged.output);
    assert!(
        !unchanged.output.contains("Errors and warnings"),
        "{}",
        unchanged.output
    );
    finish(project).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn automatic_diagnostics_respect_lsp_path_rules() {
    let project = project_allowing(
        true,
        &["--pull"],
        AccessScope::FullAccess,
        Some("allowed.rs"),
    )
    .await;
    let written = call(
        &project,
        "file_patch",
        json!({"patch":"*** Begin Patch\n*** Add File: denied.rs\n+broken\n*** End Patch"}),
    )
    .await;
    assert!(written.ok, "{}", written.output);
    assert!(!written.output.contains("Errors and warnings"));
    assert!(crate::projects::language::fixture_server::process_receipts(
        &project.fixture.root.join("project")
    )
    .is_empty());
    finish(project).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_diagnostic_in_the_fifth_edited_file_is_reported() {
    let project = project(true, &["--pull"], AccessScope::FullAccess).await;
    let names = ["one.rs", "two.rs", "three.rs", "four.rs", "five.rs"];
    for name in names {
        write(&project, name, "hello");
    }
    // Warm the fixture once. This test is about scheduling the fifth document
    // through the bounded diagnostic queue, not cold server startup time.
    let ready = lsp(&project, "hover", names[0], 1, 1).await;
    assert!(
        ready.ok,
        "fixture language server did not start: {}",
        ready.output
    );
    // The fixture reports nothing for an exact "EMPTY" document, so only the
    // first and fifth files have a warning to report.
    let files: String = names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let new_text = if index == 0 || index == 4 {
                "broken"
            } else {
                "EMPTY"
            };
            format!("*** Update File: {name}\n-hello\n+{new_text}\n")
        })
        .collect();
    let edited = call(
        &project,
        "file_patch",
        json!({"patch": format!("*** Begin Patch\n{files}*** End Patch")}),
    )
    .await;
    assert!(edited.ok, "{}", edited.output);
    assert!(
        edited.output.ends_with(
            "one.rs:1:1 warning: broken [fixture 42]\nfive.rs:1:1 warning: broken [fixture 42]"
        ),
        "{}",
        edited.output
    );
    finish(project).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_with_no_diagnostics_adds_nothing_to_an_edit() {
    let project = project(true, &[], AccessScope::FullAccess).await;
    write(&project, "a.rs", "hello\n");
    let edited = edit(&project, "a.rs", "hello", "broken").await;
    assert!(edited.ok);
    assert!(
        !edited.output.contains("Errors and warnings"),
        "{}",
        edited.output
    );
    finish(project).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn definition_references_and_hover_answer_in_project_terms() {
    let project = project(
        true,
        &[
            "--definitions",
            "--foreign-definition",
            "--references",
            "--cross-file",
        ],
        AccessScope::FullAccess,
    )
    .await;
    write(&project, "a.rs", "é🙂x\n");
    write(&project, "two.rs", "first\nlet abc = 1;\n");

    let definition = lsp(&project, "definition", "a.rs", 1, 1).await;
    assert!(definition.ok, "{}", definition.output);
    assert_eq!(definition.output, "two.rs:1:1: first");

    let references = lsp(&project, "references", "a.rs", 1, 1).await;
    assert_eq!(
        references.output,
        "a.rs:1:1: é🙂x\ntwo.rs:2:5: let abc = 1;"
    );

    // Columns count characters: the third character is x, after a 3 unit prefix.
    let hover = lsp(&project, "hover", "a.rs", 1, 3).await;
    assert!(hover.ok, "{}", hover.output);
    assert!(
        hover
            .output
            .contains(r#""position": {"line": 0, "character": 3}"#),
        "{}",
        hover.output
    );
    let bad = lsp(&project, "hover", "a.rs", 1, 9).await;
    assert!(!bad.ok, "{}", bad.output);
    finish(project).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn results_in_files_the_tool_may_not_use_are_left_out() {
    let project = project_allowing(
        true,
        &["--references", "--cross-file", "--rename"],
        AccessScope::FullAccess,
        Some("a.rs"),
    )
    .await;
    write(&project, "a.rs", "abc\n");
    write(&project, "two.rs", "first\nlet abc = 1;\n");
    let references = lsp(&project, "references", "a.rs", 1, 1).await;
    assert_eq!(references.output, "a.rs:1:1: abc");
    let renamed = rename(&project, "a.rs", "X").await;
    assert!(!renamed.ok, "{}", renamed.output);
    assert_eq!(read(&project, "a.rs"), "abc\n");
    assert_eq!(read(&project, "two.rs"), "first\nlet abc = 1;\n");
    finish(project).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_with_no_language_server_says_so() {
    let project = project(true, &["--definitions"], AccessScope::FullAccess).await;
    write(&project, "notes.txt", "text\n");
    write(&project, "tool.py", "x = 1\n");
    let unknown = lsp(&project, "definition", "notes.txt", 1, 1).await;
    assert!(!unknown.ok);
    assert_eq!(unknown.output, "No language server handles this file type.");
    let unregistered = lsp(&project, "definition", "tool.py", 1, 1).await;
    assert!(!unregistered.ok, "{}", unregistered.output);
    assert!(
        unregistered.output.to_lowercase().contains("server"),
        "{}",
        unregistered.output
    );
    finish(project).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rename_changes_the_synchronized_file_through_the_edit_path() {
    let project = project(true, &["--rename"], AccessScope::FullAccess).await;
    write(&project, "a.rs", "abc\n");
    write(&project, "two.rs", "def\n");
    let renamed = rename(&project, "a.rs", "X").await;
    assert!(renamed.ok, "{}", renamed.output);
    assert_eq!(read(&project, "a.rs"), "Xbc\n");
    assert_eq!(read(&project, "two.rs"), "def\n");
    let Some(ProjectToolDetails::FileEdits { files, .. }) = &renamed.project_details else {
        panic!("a rename reports its file changes like file_patch")
    };
    let paths: Vec<_> = files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(paths, ["a.rs"]);

    let empty = rename(&project, "a.rs", "").await;
    assert!(!empty.ok, "{}", empty.output);
    assert_eq!(read(&project, "a.rs"), "Xbc\n");
    finish(project).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rename_outside_the_project_changes_nothing() {
    let project = project(
        true,
        &["--rename", "--cross-file", "--rename-outside"],
        AccessScope::FullAccess,
    )
    .await;
    write(&project, "a.rs", "abc\n");
    write(&project, "two.rs", "def\n");
    let refused = rename(&project, "a.rs", "X").await;
    assert!(!refused.ok);
    assert!(
        refused.output.contains("outside the project"),
        "{}",
        refused.output
    );
    assert_eq!(read(&project, "a.rs"), "abc\n");
    assert_eq!(read(&project, "two.rs"), "def\n");
    finish(project).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rename_made_for_an_older_version_changes_nothing() {
    let project = project(
        true,
        &["--rename", "--stale-rename"],
        AccessScope::FullAccess,
    )
    .await;
    write(&project, "a.rs", "abc\n");
    let refused = rename(&project, "a.rs", "X").await;
    assert!(!refused.ok, "{}", refused.output);
    assert!(
        refused.output.contains("older version"),
        "{}",
        refused.output
    );
    assert_eq!(read(&project, "a.rs"), "abc\n");
    finish(project).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rename_with_a_non_integer_version_changes_nothing() {
    let project = project(
        true,
        &["--rename", "--float-rename"],
        AccessScope::FullAccess,
    )
    .await;
    write(&project, "a.rs", "abc\n");
    let refused = rename(&project, "a.rs", "X").await;
    assert!(!refused.ok, "{}", refused.output);
    assert!(
        refused.output.contains("invalid document version"),
        "{}",
        refused.output
    );
    assert_eq!(read(&project, "a.rs"), "abc\n");
    finish(project).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restricted_access_starts_no_language_server() {
    for scope in [AccessScope::ReadOnly, AccessScope::WorkspaceWrite] {
        let project = project(true, &["--definitions", "--rename"], scope).await;
        assert!(!declares_lsp(&project).await);
        write(&project, "a.rs", "abc\n");
        // Keep the effect-time check even for a caller bypassing the catalog.
        let definition = lsp(&project, "definition", "a.rs", 1, 1).await;
        assert!(!definition.ok);
        let refused = rename(&project, "a.rs", "X").await;
        assert!(!refused.ok);
        assert_eq!(read(&project, "a.rs"), "abc\n");
        finish(project).await;
    }
}
