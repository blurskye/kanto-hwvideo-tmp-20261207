//! Scripted typed clients; no PTY/process/network, providers or canonical data.
use super::*;
mod dock;
use crossterm::event::{KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
use kanto_client::connection::ResourceContext;
use kanto_client::terminal::TerminalCallError;
use kanto_contracts::projects::{editor::*, file_tree::*, language::*, terminal::*};
use kanto_frontend_shared::editor::Buffer;
use std::{
    collections::VecDeque,
    future::Future,
    sync::{Arc, Mutex},
};

#[derive(Clone, Default)]
struct Script {
    state: Arc<Mutex<ScriptState>>,
}
#[derive(Default)]
struct ScriptState {
    files: VecDeque<Result<FileSnapshot, ClientError>>,
    listings: VecDeque<Result<DirectoryListing, ClientError>>,
    listing_requests: Vec<ListDirectory>,
    saves: VecDeque<Result<SaveOutcome, ClientError>>,
    terminals: VecDeque<Result<TerminalSnapshot, TerminalCallError>>,
    opens: Vec<FileTarget>,
    save_requests: Vec<SaveFile>,
    starts: Vec<StartTerminal>,
    commands: Vec<TerminalCommand>,
    reads: Vec<ReadTerminal>,
    language_opens: Vec<OpenDocument>,
    changes: Vec<ChangeDocument>,
    syntax: Vec<SyntaxRequest>,
    syntax_spans: VecDeque<SyntaxSpan>,
}
impl ProjectFilesConnection for Script {
    async fn list_directory(
        &self,
        request: ListDirectory,
    ) -> Result<DirectoryListing, ClientError> {
        let mut state = self.state.lock().unwrap();
        state.listing_requests.push(request.clone());
        state.listings.pop_front().unwrap_or_else(|| {
            Ok(DirectoryListing::Page(DirectoryPage {
                target: request.target,
                revision: DirectoryRevision("ab".repeat(32)),
                entries: vec![],
                next_cursor: None,
                scan_truncated: false,
                skipped_non_utf8: 0,
                skipped_unsafe_names: 0,
            }))
        })
    }
}
impl EditorConnection for Script {
    async fn open_file(&self, target: FileTarget) -> Result<FileSnapshot, ClientError> {
        let mut state = self.state.lock().unwrap();
        state.opens.push(target);
        state.files.pop_front().expect("scripted file result")
    }
    async fn save_file(&self, request: SaveFile) -> Result<SaveOutcome, ClientError> {
        let mut state = self.state.lock().unwrap();
        state.save_requests.push(request);
        state.saves.pop_front().expect("scripted save result")
    }
}
impl TerminalConnection for Script {
    async fn start_terminal(
        &self,
        request: StartTerminal,
    ) -> Result<TerminalSnapshot, TerminalCallError> {
        let mut state = self.state.lock().unwrap();
        state.starts.push(request);
        state
            .terminals
            .pop_front()
            .expect("scripted terminal start")
    }
    async fn read_terminal(
        &self,
        request: ReadTerminal,
    ) -> Result<TerminalSnapshot, TerminalCallError> {
        let mut state = self.state.lock().unwrap();
        state.reads.push(request);
        state.terminals.pop_front().expect("scripted terminal read")
    }
    async fn command_terminal(
        &self,
        request: TerminalCommand,
    ) -> Result<TerminalSnapshot, TerminalCallError> {
        let mut state = self.state.lock().unwrap();
        state.commands.push(request);
        state
            .terminals
            .pop_front()
            .expect("scripted terminal command")
    }
}
impl LanguageConnection for Script {
    async fn trusted_language_servers(&self) -> Result<Vec<TrustedServerView>, ClientError> {
        Err(ClientError::Incompatible)
    }
    async fn known_language_servers(
        &self,
    ) -> Result<Vec<kanto_contracts::lsp::KnownLspServer>, ClientError> {
        Err(ClientError::Incompatible)
    }
    async fn register_language_server(
        &self,
        _server: kanto_contracts::lsp::LspServerConfig,
    ) -> Result<(), ClientError> {
        Err(ClientError::Incompatible)
    }
    async fn open_language_document(
        &self,
        request: OpenDocument,
    ) -> Result<DocumentOpened, ClientError> {
        let result = DocumentOpened {
            document: DocumentVersion {
                scope: request.scope.clone(),
                document_id: "doc".into(),
                revision: request.revision,
            },
            syntax: SyntaxSupport::TreeSitter,
        };
        self.state.lock().unwrap().language_opens.push(request);
        Ok(result)
    }
    async fn change_language_document(
        &self,
        request: ChangeDocument,
    ) -> Result<DocumentVersion, ClientError> {
        let result = DocumentVersion {
            revision: request.next_revision,
            ..request.document.clone()
        };
        self.state.lock().unwrap().changes.push(request);
        Ok(result)
    }
    async fn project_syntax(&self, request: SyntaxRequest) -> Result<SyntaxView, ClientError> {
        let mut state = self.state.lock().unwrap();
        let result = SyntaxView {
            document: request.document.clone(),
            queried_range: request.range,
            support: SyntaxSupport::TreeSitter,
            highlights: vec![state
                .syntax_spans
                .pop_front()
                .unwrap_or_else(|| SyntaxSpan {
                    range: ByteRange { start: 0, end: 2 },
                    capture: "keyword".into(),
                })],
            folds: vec![],
        };
        state.syntax.push(request);
        Ok(result)
    }
    async fn project_language_operation(
        &self,
        _: LanguageRequest,
    ) -> Result<LanguageReply, ClientError> {
        Err(ClientError::Incompatible)
    }
    async fn validate_language_edits(
        &self,
        _: ValidateEdits,
    ) -> Result<Vec<BufferEditProposal>, ClientError> {
        Err(ClientError::Incompatible)
    }
    async fn close_language_document(&self, _: DocumentVersion) -> Result<(), ClientError> {
        Ok(())
    }
    async fn cancel_language_request(&self, _: CancelLanguageRequest) -> Result<(), ClientError> {
        Ok(())
    }
}
fn ready<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    match future
        .as_mut()
        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
    {
        std::task::Poll::Ready(result) => result,
        _ => panic!("fixture must be ready"),
    }
}
fn client(script: Script) -> ClientSession<Script> {
    ClientSession::new(
        script,
        ResourceContext {
            runtime_id: "runtime-a".into(),
            principal_id: "principal-a".into(),
            project_directory_id: Some("project-a".into()),
        },
    )
}
fn workspace() -> (Workbench<Script>, Script, ClientSession<Script>) {
    let script = Script::default();
    let session = client(script.clone());
    let mut workspace = Workbench::new(session.clone(), 7, "unique-owner-epoch".into()).unwrap();
    // These retained Vim/Undo fixtures deliberately opt in; production defaults
    // remain plain, as the separate modal preference regressions require.
    workspace
        .apply_editor_preferences(kanto_contracts::configuration::EditorPreferences {
            vim_mode: true,
            ..Default::default()
        })
        .unwrap();
    (workspace, script, session)
}
#[test]
fn new_tool_chooser_opens_without_terminal_or_file_effects() {
    let (mut workspace, script, _) = workspace();
    assert_eq!(workspace.projection().section, WorkbenchSection::NewTool);
    workspace.open(WorkbenchSection::NewTool);
    for _ in 0..3 {
        assert!(workspace.poll(Rect::new(0, 0, 80, 24)).is_empty());
    }
    assert!(press(&mut workspace, KeyCode::Char('b')).jobs.is_empty());
    assert_eq!(workspace.section, WorkbenchSection::NewTool);
    press(&mut workspace, KeyCode::Esc);
    assert!(!workspace.projection().open);
    workspace.open(WorkbenchSection::NewTool);
    assert_eq!(workspace.section, WorkbenchSection::NewTool);
    let state = script.state.lock().unwrap();
    assert!(state.starts.is_empty() && state.reads.is_empty());
    assert!(state.opens.is_empty() && state.listing_requests.is_empty());
}

#[test]
fn chooser_t_reaches_existing_terminal_start() {
    let (mut workspace, script, session) = workspace();
    workspace.open(WorkbenchSection::NewTool);
    assert!(press(&mut workspace, KeyCode::Char('t')).jobs.is_empty());
    assert!(workspace.terminal_focused());
    assert!(press(&mut workspace, KeyCode::F(2)).jobs.is_empty());
    script
        .state
        .lock()
        .unwrap()
        .terminals
        .push_back(Ok(snapshot(1, 1, TerminalPhase::Running, false)));
    let input = press(&mut workspace, KeyCode::Enter);
    settle(&mut workspace, &session, input.jobs);
    assert_eq!(script.state.lock().unwrap().starts.len(), 1);
}

#[test]
fn chooser_e_reaches_existing_project_listing() {
    let (mut workspace, script, session) = workspace();
    workspace.open(WorkbenchSection::NewTool);
    assert!(press(&mut workspace, KeyCode::Char('e')).jobs.is_empty());
    assert_eq!(workspace.section, WorkbenchSection::Editor);
    let jobs = workspace.poll(Rect::new(0, 0, 80, 24));
    settle(&mut workspace, &session, jobs);
    assert_eq!(script.state.lock().unwrap().listing_requests.len(), 1);
    assert!(script.state.lock().unwrap().starts.is_empty());
}

#[test]
fn chooser_s_reaches_existing_subagents_owner() {
    let (mut workspace, _, session) = workspace();
    let mut agents = subagents::SubagentsPane::new(session, 7, None).unwrap();
    workspace.open(WorkbenchSection::NewTool);
    assert!(press(&mut workspace, KeyCode::Char('s')).jobs.is_empty());
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    let mut rendered = false;
    terminal
        .draw(|frame| {
            let area = frame.area();
            draw_with(
                frame,
                area,
                &workspace.projection(),
                |section, frame, body| {
                    assert_eq!(section, WorkbenchSection::Subagents);
                    subagents::render(frame, body, &agents, true, false);
                    rendered = true;
                    true
                },
            );
        })
        .unwrap();
    assert!(rendered);
    assert!(matches!(
        agents.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE)),
        Some(subagents::SubagentIntent::Refresh)
    ));
}

#[test]
fn chooser_buffers_keep_selection_and_section_navigation_at_both_sizes() {
    let (mut workspace, _, _) = workspace();
    workspace.open(WorkbenchSection::NewTool);
    press(&mut workspace, KeyCode::Down);
    for no_color in [false, true] {
        for (width, height) in [(80, 24), (160, 48)] {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    let mut projection = workspace.projection();
                    projection.no_color = no_color;
                    draw(frame, area, &projection);
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            println!("Chooser {width}x{height} NO_COLOR={no_color}");
            for row in buffer.content.chunks(usize::from(width)) {
                println!(
                    "{}",
                    row.iter().map(|cell| cell.symbol()).collect::<String>()
                );
            }
            assert!(buffer.content.iter().any(|cell| {
                cell.symbol() == "E"
                    && cell.modifier.contains(Modifier::BOLD)
                    && if no_color {
                        cell.modifier.contains(Modifier::REVERSED)
                    } else {
                        cell.bg == theme::SELECTED
                    }
            }));
            if no_color {
                assert!(buffer.content.iter().all(|cell| {
                    cell.fg == ratatui::style::Color::Reset
                        && cell.bg == ratatui::style::Color::Reset
                }));
            }
        }
    }
    press(&mut workspace, KeyCode::Enter);
    assert_eq!(workspace.section, WorkbenchSection::Editor);
    press(&mut workspace, KeyCode::F(6));
    assert_eq!(workspace.section, WorkbenchSection::Subagents);
}

#[test]
fn default_plain_workspace_requires_explicit_vim_choice_and_keeps_exact_undo() {
    let script = Script::default();
    let session = client(script.clone());
    let mut workspace = Workbench::new(session.clone(), 7, "plain-owner".into()).unwrap();
    open(
        &mut workspace,
        &script,
        &session,
        "plain.rs",
        "字\r\nlast\n",
    );
    press(&mut workspace, KeyCode::Char('i'));
    assert_eq!(
        workspace.selected_buffer().unwrap().source(),
        "i字\r\nlast\n"
    );
    let retained = workspace.selected_buffer().unwrap() as *const _;
    workspace
        .apply_editor_preferences(kanto_contracts::configuration::EditorPreferences {
            vim_mode: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(workspace.selected_buffer().unwrap() as *const _, retained);
    assert_eq!(
        workspace.selected_buffer().unwrap().source(),
        "i字\r\nlast\n"
    );
    press(&mut workspace, KeyCode::Char('u'));
    assert_eq!(
        workspace.selected_buffer().unwrap().source(),
        "字\r\nlast\n"
    );
}
fn key(code: KeyCode, modifiers: KeyModifiers) -> Event {
    Event::Key(KeyEvent::new(code, modifiers))
}
fn press(workspace: &mut Workbench<Script>, code: KeyCode) -> WorkbenchInput<Script> {
    workspace.handle_input(&key(code, KeyModifiers::NONE))
}
fn settle(
    workspace: &mut Workbench<Script>,
    session: &ClientSession<Script>,
    jobs: Vec<WorkbenchJob<Script>>,
) {
    for job in jobs {
        workspace.apply(ready(job.execute()), session).unwrap();
    }
}
fn file(path: &str, text: &str, revision: &str) -> FileSnapshot {
    FileSnapshot {
        target: FileTarget {
            project_directory_id: "project-a".into(),
            path: path.into(),
        },
        content: text.into(),
        revision: FileRevision(revision.repeat(32)),
    }
}
fn snapshot(
    revision: u64,
    next_sequence: u64,
    phase: TerminalPhase,
    cleanup: bool,
) -> TerminalSnapshot {
    TerminalSnapshot {
        scope: TerminalScope {
            runtime_id: "runtime-a".into(),
            project_directory_id: "project-a".into(),
            chat_id: 7,
        },
        session_id: "terminal-one".into(),
        revision,
        next_sequence,
        status: TerminalStatus {
            phase,
            exit_code: None,
            signal: None,
            cleanup_confirmed: cleanup,
            output_bytes: 0,
            detail: None,
        },
        screen: None,
    }
}
fn start(workspace: &mut Workbench<Script>, script: &Script, session: &ClientSession<Script>) {
    workspace.open(WorkbenchSection::Terminal);
    assert!(press(workspace, KeyCode::F(2)).jobs.is_empty());
    assert!(
        script.state.lock().unwrap().starts.is_empty(),
        "opening acknowledgement is not consent"
    );
    script
        .state
        .lock()
        .unwrap()
        .terminals
        .push_back(Ok(snapshot(1, 1, TerminalPhase::Running, false)));
    let input = press(workspace, KeyCode::Enter);
    settle(workspace, session, input.jobs);
}
fn open(
    workspace: &mut Workbench<Script>,
    script: &Script,
    session: &ClientSession<Script>,
    path: &str,
    source: &str,
) {
    script
        .state
        .lock()
        .unwrap()
        .files
        .push_back(Ok(file(path, source, "ab")));
    let job = workspace.open_file(path.into()).unwrap().unwrap();
    settle(workspace, session, vec![job]);
    workspace.open(WorkbenchSection::Editor);
}

fn listing(path: &str, entries: Vec<DirectoryEntry>) -> DirectoryListing {
    DirectoryListing::Page(DirectoryPage {
        target: DirectoryTarget {
            project_directory_id: "project-a".into(),
            path: path.into(),
        },
        revision: DirectoryRevision("ab".repeat(32)),
        entries,
        next_cursor: None,
        scan_truncated: false,
        skipped_non_utf8: 0,
        skipped_unsafe_names: 0,
    })
}
fn entry(name: &str, kind: EntryKind) -> DirectoryEntry {
    DirectoryEntry {
        name: name.into(),
        kind,
    }
}
fn paint_buffer(workspace: &Workbench<Script>, width: u16) -> ratatui::buffer::Buffer {
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 24)).unwrap();
    terminal
        .draw(|frame| {
            let area = frame.area();
            draw(frame, area, &workspace.projection());
        })
        .unwrap();
    terminal.backend().buffer().clone()
}

fn painted(workspace: &Workbench<Script>, width: u16) -> String {
    paint_buffer(workspace, width)
        .content
        .iter()
        .map(|c| c.symbol())
        .collect()
}
#[test]
fn listing_opens_only_with_editor_and_directory_navigation_retains_buffer_undo_identity() {
    let (mut workspace, script, session) = workspace();
    assert!(workspace.poll(Rect::new(0, 0, 100, 24)).is_empty());
    let root = || {
        listing(
            "",
            vec![
                entry(".hidden", EntryKind::File),
                entry("link", EntryKind::Symlink),
                entry("src", EntryKind::Directory),
                entry("unchanged", EntryKind::File),
            ],
        )
    };
    script.state.lock().unwrap().listings.push_back(Ok(root()));
    workspace.open(WorkbenchSection::Editor);
    let jobs = workspace.poll(Rect::new(0, 0, 100, 24));
    settle(&mut workspace, &session, jobs);
    assert_eq!(
        script.state.lock().unwrap().listing_requests[0].target.path,
        ""
    );
    press(&mut workspace, KeyCode::Down); // root -> directories-first src
    script
        .state
        .lock()
        .unwrap()
        .listings
        .push_back(Ok(listing("src", vec![entry("main.rs", EntryKind::File)])));
    let input = press(&mut workspace, KeyCode::Enter);
    settle(&mut workspace, &session, input.jobs);
    press(&mut workspace, KeyCode::Right); // expanded src -> exact child
    script
        .state
        .lock()
        .unwrap()
        .files
        .push_back(Ok(file("src/main.rs", "saved", "ab")));
    let input = press(&mut workspace, KeyCode::Enter);
    settle(&mut workspace, &session, input.jobs);
    let id = workspace.files.tabs[0].id;
    press(&mut workspace, KeyCode::Char('i'));
    workspace.handle_input(&Event::Paste("local ".into()));
    assert!(workspace.selected_buffer().unwrap().dirty());
    workspace.handle_input(&key(KeyCode::Char('e'), KeyModifiers::CONTROL));
    assert!(press(&mut workspace, KeyCode::Left).jobs.is_empty()); // child -> src
    assert!(press(&mut workspace, KeyCode::Left).jobs.is_empty()); // collapse
    assert!(press(&mut workspace, KeyCode::Right).jobs.is_empty()); // cached expansion
    assert!(press(&mut workspace, KeyCode::Right).jobs.is_empty()); // child
    assert!(
        press(&mut workspace, KeyCode::Enter).jobs.is_empty(),
        "existing buffer is not re-read or recreated"
    );
    assert_eq!(workspace.files.tabs[0].id, id);
    assert_eq!(workspace.selected_buffer().unwrap().source(), "local saved");
    assert_eq!(script.state.lock().unwrap().opens.len(), 1);
    workspace.handle_input(&key(KeyCode::Char('z'), KeyModifiers::CONTROL));
    assert_eq!(workspace.selected_buffer().unwrap().source(), "saved");
    assert_eq!(
        script
            .state
            .lock()
            .unwrap()
            .listing_requests
            .iter()
            .map(|r| r.target.path.as_str())
            .collect::<Vec<_>>(),
        ["", "src"]
    );
}
#[test]
fn listing_refresh_and_scope_generation_reject_late_results_and_symlinks_never_open() {
    let (mut workspace, script, session) = workspace();
    workspace.open(WorkbenchSection::Editor);
    let old = workspace.poll(Rect::new(0, 0, 100, 24)).pop().unwrap();
    let new = press(&mut workspace, KeyCode::Char('r'))
        .jobs
        .pop()
        .unwrap();
    script
        .state
        .lock()
        .unwrap()
        .listings
        .push_back(Ok(listing("", vec![entry("old", EntryKind::File)])));
    assert_eq!(
        workspace.apply(ready(old.execute()), &session),
        Err(ClientError::StaleContext)
    );
    script
        .state
        .lock()
        .unwrap()
        .listings
        .push_back(Ok(listing("", vec![entry("link", EntryKind::Symlink)])));
    settle(&mut workspace, &session, vec![new]);
    press(&mut workspace, KeyCode::Down); // root -> symlink
    assert!(press(&mut workspace, KeyCode::Enter).jobs.is_empty());
    assert!(script.state.lock().unwrap().opens.is_empty());
    assert!(painted(&workspace, 100).contains("not followed"));
    let stale = press(&mut workspace, KeyCode::Char('r'))
        .jobs
        .pop()
        .unwrap();
    script
        .state
        .lock()
        .unwrap()
        .listings
        .push_back(Ok(listing("", vec![entry("private", EntryKind::File)])));
    assert_eq!(
        workspace.apply(ready(stale.execute()), &client(script.clone())),
        Err(ClientError::StaleContext)
    );
    assert!(!painted(&workspace, 100).contains("private"));
}
#[test]
fn bounded_more_pages_stale_cursors_partial_scans_and_refresh_failures_are_honest() {
    let (mut workspace, script, session) = workspace();
    workspace.open(WorkbenchSection::Editor);
    let mut first = match listing(
        "",
        (0..128)
            .map(|i| entry(&format!("f{i:03}"), EntryKind::File))
            .collect(),
    ) {
        DirectoryListing::Page(page) => page,
        _ => unreachable!(),
    };
    first.next_cursor = Some(DirectoryCursor {
        target: first.target.clone(),
        revision: first.revision.clone(),
        after: "f127".into(),
    });
    script
        .state
        .lock()
        .unwrap()
        .listings
        .push_back(Ok(DirectoryListing::Page(first)));
    let jobs = workspace.poll(Rect::new(0, 0, 100, 24));
    settle(&mut workspace, &session, jobs);
    assert!(painted(&workspace, 100).contains("m next page"));
    script
        .state
        .lock()
        .unwrap()
        .listings
        .push_back(Ok(listing("", vec![entry("f128", EntryKind::File)])));
    let input = press(&mut workspace, KeyCode::Char('m'));
    settle(&mut workspace, &session, input.jobs);
    assert_eq!(
        script.state.lock().unwrap().listing_requests[1]
            .cursor
            .as_ref()
            .unwrap()
            .after,
        "f127"
    );
    press(&mut workspace, KeyCode::End);
    assert!(painted(&workspace, 100).contains("f128"));
    assert_eq!(
        script.state.lock().unwrap().listing_requests.len(),
        2,
        "pagination is explicit, not recursive preloading"
    );
    script
        .state
        .lock()
        .unwrap()
        .listings
        .push_back(Ok(DirectoryListing::StaleCursor));
    let input = press(&mut workspace, KeyCode::Char('r'));
    settle(&mut workspace, &session, input.jobs);
    assert!(painted(&workspace, 100).contains("f128"));
    assert!(!painted(&workspace, 100).contains("Directory changed"));
    let mut partial = match listing("", vec![entry("visible", EntryKind::File)]) {
        DirectoryListing::Page(page) => page,
        _ => unreachable!(),
    };
    partial.scan_truncated = true;
    script
        .state
        .lock()
        .unwrap()
        .listings
        .push_back(Ok(DirectoryListing::Page(partial)));
    let input = press(&mut workspace, KeyCode::Char('r'));
    settle(&mut workspace, &session, input.jobs);
    assert!(!painted(&workspace, 100).contains("Partial scan"));
    assert!(painted(&workspace, 100).contains("visible"));
    script
        .state
        .lock()
        .unwrap()
        .listings
        .push_back(Err(ClientError::Forbidden));
    let input = press(&mut workspace, KeyCode::Char('r'));
    settle(&mut workspace, &session, input.jobs);
    assert!(!painted(&workspace, 100).contains("visible"));
    assert!(workspace.files.tabs.is_empty());
}
#[test]
fn useful_workspace_hierarchy_and_narrow_files_editor_focus_preserve_exact_source() {
    let (mut workspace, script, session) = workspace();
    workspace.open(WorkbenchSection::Editor);
    script
        .state
        .lock()
        .unwrap()
        .listings
        .push_back(Ok(listing("", vec![entry("clean.rs", EntryKind::File)])));
    let jobs = workspace.poll(Rect::new(0, 0, 100, 24));
    settle(&mut workspace, &session, jobs);
    let wide = painted(&workspace, 100);
    assert!(wide.contains("Workspace"));
    assert!(wide.contains("Explorer"));
    assert!(wide.contains("No file open"));
    assert!(!wide.contains("Chat 7"));
    assert!(!wide.contains("listing unavailable"));
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).unwrap();
    terminal
        .draw(|frame| {
            let area = frame.area();
            let mut projection = workspace.projection();
            projection.context_label = Some("Project name");
            draw(frame, area, &projection);
        })
        .unwrap();
    let labelled = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|c| c.symbol())
        .collect::<String>();
    assert!(labelled.contains("Workspace · Project name"));
    script
        .state
        .lock()
        .unwrap()
        .files
        .push_back(Ok(file("clean.rs", "retained source", "ab")));
    press(&mut workspace, KeyCode::Down); // root -> clean.rs
    let input = press(&mut workspace, KeyCode::Enter);
    settle(&mut workspace, &session, input.jobs);
    assert!(painted(&workspace, 60).contains("retained source"));
    workspace.handle_input(&key(KeyCode::Char('e'), KeyModifiers::CONTROL));
    assert!(painted(&workspace, 60).contains("Explorer"));
    assert!(!painted(&workspace, 60).contains("retained source"));
    workspace.handle_input(&key(KeyCode::Left, KeyModifiers::CONTROL));
    assert_eq!(
        workspace.selected_buffer().unwrap().source(),
        "retained source"
    );
    workspace.open(WorkbenchSection::Editor);
    workspace.handle_input(&key(KeyCode::Char('e'), KeyModifiers::CONTROL));
    assert!(painted(&workspace, 60).contains("retained source"));
}

#[test]
fn workspace_borders_divide_files_and_editor_and_show_focus_without_moving_content() {
    let (mut workspace, _, _) = workspace();
    workspace.open(WorkbenchSection::Editor);
    for (width, height) in [(100, 24), (80, 24), (13, 7), (1, 1)] {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                draw(frame, area, &workspace.projection());
            })
            .unwrap();
        if width >= 70 {
            let buffer = terminal.backend().buffer();
            assert_eq!(buffer[(0, 0)].symbol(), "╭");
            assert_eq!(buffer[(width - 1, height - 2)].symbol(), "╯");
            assert_eq!(buffer[(0, 3)].symbol(), "│");
            let divider = 1 + 28.min(width - 2 - 41);
            assert_eq!(buffer[(divider, 2)].symbol(), "│");
            assert_eq!(buffer[(divider, 6)].symbol(), "│");
            let active = buffer[(0, 6)].fg;
            terminal
                .draw(|frame| {
                    let mut projection = workspace.projection();
                    projection.focused = false;
                    let area = frame.area();
                    draw(frame, area, &projection);
                })
                .unwrap();
            assert_ne!(terminal.backend().buffer()[(0, 6)].fg, active);
            terminal
                .draw(|frame| {
                    let mut projection = workspace.projection();
                    projection.no_color = true;
                    let area = frame.area();
                    draw(frame, area, &projection);
                })
                .unwrap();
            assert_eq!(terminal.backend().buffer()[(divider, 6)].symbol(), "│");
        }
    }
}

#[test]
fn explicit_chat_scope_no_cwd_no_auto_open_and_narrow_focus_retains_split() {
    let (mut workspace, script, _) = workspace();
    assert!(!workspace.projection().open);
    assert_eq!(workspace.projection().split_percent, 54);
    assert!(workspace.poll(Rect::new(0, 0, 186, 40)).is_empty());
    let mut missing = ResourceContext {
        runtime_id: "runtime-a".into(),
        principal_id: "principal-a".into(),
        project_directory_id: None,
    };
    assert!(Workbench::new(
        ClientSession::new(script.clone(), missing.clone()),
        7,
        "e".into()
    )
    .is_err());
    missing.project_directory_id = Some("project-a".into());
    assert!(Workbench::new(ClientSession::new(script, missing), 0, "e".into()).is_err());
    workspace.open(WorkbenchSection::Editor);
    let wide = workspace.geometry(Rect::new(0, 1, 186, 40));
    assert_eq!(wide.pane.unwrap().width, 99);
    assert_eq!(wide.chat.width + wide.pane.unwrap().width + 1, 186);
    workspace.resize_split(6);
    let narrow = workspace.geometry(Rect::new(0, 1, 80, 22));
    assert!(narrow.narrow);
    assert_eq!(narrow.chat.width, 0);
    workspace.handle_input(&key(KeyCode::Left, KeyModifiers::CONTROL));
    assert!(
        workspace.projection().open,
        "only the root transfers focus; a focus key must not close the pane"
    );
    workspace.close_view();
    assert!(!workspace.projection().open);
    workspace.open(WorkbenchSection::Editor);
    assert_eq!(workspace.projection().split_percent, 60);
}
#[test]
fn dirty_revision_conflict_and_undo_survive_close_back_reopen() {
    let (mut workspace, script, session) = workspace();
    open(&mut workspace, &script, &session, "src/日本.rs", "é");
    press(&mut workspace, KeyCode::Char('i'));
    press(&mut workspace, KeyCode::End);
    workspace.handle_input(&Event::Paste("👩‍💻".into()));
    assert_eq!(workspace.files.tabs[0].buffer.source(), "é👩‍💻");
    script
        .state
        .lock()
        .unwrap()
        .saves
        .push_back(Ok(SaveOutcome::Conflict {
            current_revision: FileRevision("cd".repeat(32)),
        }));
    let job = workspace.save_buffer().unwrap();
    settle(&mut workspace, &session, vec![job]);
    assert_eq!(workspace.files.tabs[0].buffer.source(), "é👩‍💻");
    assert!(!workspace.can_retire());
    assert!(workspace.close_file().is_err());
    workspace.close_view();
    workspace.open(WorkbenchSection::Editor);
    workspace.handle_input(&key(KeyCode::Char('z'), KeyModifiers::CONTROL));
    assert_eq!(workspace.files.tabs[0].buffer.source(), "é");
    assert!(
        painted(&workspace, 80).contains("The file changed. Review it before saving."),
        "clean Undo checkpoint must not mask conflict"
    );
    assert_eq!(
        script.state.lock().unwrap().save_requests[0].expected_revision,
        FileRevision("ab".repeat(32))
    );
}
#[test]
fn save_acknowledges_captured_checkpoint_not_newer_text_or_undo() {
    let (mut workspace, script, session) = workspace();
    open(&mut workspace, &script, &session, "a.rs", "a");
    press(&mut workspace, KeyCode::Char('i'));
    press(&mut workspace, KeyCode::End);
    press(&mut workspace, KeyCode::Char('b'));
    let job = workspace.save_buffer().unwrap();
    press(&mut workspace, KeyCode::Char('c'));
    assert_eq!(
        workspace.selected_buffer().unwrap().source(),
        "ab",
        "pending UI mutation is blocked"
    );
    // An already admitted/programmatic edit must still not be lost on save ack.
    let buffer = &mut workspace.files.tabs[0].buffer;
    buffer.insert(buffer.revision(), "c").unwrap();
    script
        .state
        .lock()
        .unwrap()
        .saves
        .push_back(Ok(SaveOutcome::Saved {
            file: file("a.rs", "ab", "cd"),
        }));
    settle(&mut workspace, &session, vec![job]);
    assert_eq!(workspace.files.tabs[0].buffer.source(), "abc");
    assert!(workspace.files.tabs[0].buffer.dirty());
    workspace.handle_input(&key(KeyCode::Char('z'), KeyModifiers::CONTROL));
    assert_eq!(workspace.files.tabs[0].buffer.source(), "ab");
    assert!(!workspace.files.tabs[0].buffer.dirty());
}
#[test]
fn uncertain_save_reconciles_with_read_never_blind_write_retry() {
    let (mut workspace, script, session) = workspace();
    open(&mut workspace, &script, &session, "a.rs", "a");
    press(&mut workspace, KeyCode::Char('i'));
    press(&mut workspace, KeyCode::End);
    press(&mut workspace, KeyCode::Char('b'));
    let save = workspace.save_buffer().unwrap();
    script
        .state
        .lock()
        .unwrap()
        .saves
        .push_back(Err(ClientError::Offline));
    settle(&mut workspace, &session, vec![save]);
    assert_eq!(script.state.lock().unwrap().save_requests.len(), 1);
    assert!(!workspace.can_retire());
    script
        .state
        .lock()
        .unwrap()
        .files
        .push_back(Ok(file("a.rs", "ab", "cd")));
    let input = press(&mut workspace, KeyCode::F(3));
    settle(&mut workspace, &session, input.jobs);
    assert!(workspace.can_retire());
    assert!(workspace.files.tabs[0].buffer.can_undo());
    assert_eq!(script.state.lock().unwrap().save_requests.len(), 1);
    assert_eq!(script.state.lock().unwrap().opens.len(), 2);
}
#[test]
fn exact_file_tabs_keep_buffer_identity_selection_and_find_multicursor_replace() {
    let (mut workspace, script, session) = workspace();
    open(&mut workspace, &script, &session, "one", "foo foo");
    let first = workspace.files.tabs[0].id;
    press(&mut workspace, KeyCode::Char('i'));
    workspace.handle_input(&key(KeyCode::Char('f'), KeyModifiers::CONTROL));
    workspace.handle_input(&Event::Paste("foo".into()));
    workspace.handle_input(&key(KeyCode::Char('a'), KeyModifiers::CONTROL));
    press(&mut workspace, KeyCode::Esc);
    workspace.handle_input(&Event::Paste("界".into()));
    assert_eq!(workspace.files.tabs[0].buffer.source(), "界 界");
    assert_eq!(workspace.files.tabs[0].buffer.selections().len(), 2);
    workspace.handle_input(&key(KeyCode::Char('z'), KeyModifiers::CONTROL));
    assert_eq!(workspace.files.tabs[0].buffer.source(), "foo foo");
    open(&mut workspace, &script, &session, "two", "other");
    assert!(workspace.open_file("one".into()).unwrap().is_none());
    assert_eq!(workspace.files.tabs[workspace.files.selected].id, first);
    assert!(workspace.files.tabs[0].buffer.can_redo());
    assert!(workspace.open_file("../escape".into()).is_err());
    assert_eq!(script.state.lock().unwrap().opens.len(), 2);
    let copied = workspace.handle_input(&key(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert_eq!(copied.copy.as_deref(), Some("foo\nfoo"));
    assert_eq!(workspace.files.tabs[0].buffer.selections().len(), 2);
}
#[test]
fn discard_is_explicit_revision_bound_and_pending_write_cannot_be_abandoned() {
    let (mut workspace, script, session) = workspace();
    open(&mut workspace, &script, &session, "a.rs", "a");
    press(&mut workspace, KeyCode::Char('i'));
    press(&mut workspace, KeyCode::Char('b'));
    workspace.handle_input(&key(KeyCode::F(8), KeyModifiers::CONTROL));
    press(&mut workspace, KeyCode::Esc);
    assert_eq!(workspace.files.tabs[0].buffer.source(), "ba");
    workspace.handle_input(&key(KeyCode::F(8), KeyModifiers::CONTROL));
    // Programmatic edits while the confirmation is open must invalidate it.
    let buffer = &mut workspace.files.tabs[0].buffer;
    buffer.insert(buffer.revision(), "new").unwrap();
    assert!(press(&mut workspace, KeyCode::Enter).jobs.is_empty());
    assert_eq!(workspace.files.tabs[0].buffer.source(), "bnewa");
    let pending_write = workspace.save_buffer().unwrap();
    drop(pending_write);
    workspace.handle_input(&key(KeyCode::F(8), KeyModifiers::CONTROL));
    assert!(press(&mut workspace, KeyCode::Enter).jobs.is_empty());
    assert!(!workspace.can_retire());
}
#[test]
fn late_open_does_not_steal_newer_file_selection_and_fresh_session_rejects_read() {
    let (mut workspace, script, session) = workspace();
    let first = workspace.open_file("one".into()).unwrap().unwrap();
    let second = workspace.open_file("two".into()).unwrap().unwrap();
    script
        .state
        .lock()
        .unwrap()
        .files
        .push_back(Ok(file("two", "two", "ab")));
    settle(&mut workspace, &session, vec![second]);
    script
        .state
        .lock()
        .unwrap()
        .files
        .push_back(Ok(file("one", "one", "ab")));
    settle(&mut workspace, &session, vec![first]);
    assert_eq!(workspace.selected_buffer().unwrap().target.path, "two");
    assert_eq!(workspace.files.tabs.len(), 2);
    let third = workspace.open_file("three".into()).unwrap().unwrap();
    script
        .state
        .lock()
        .unwrap()
        .files
        .push_back(Ok(file("three", "private", "ab")));
    assert_eq!(
        workspace.apply(ready(third.execute()), &client(script.clone())),
        Err(ClientError::StaleContext)
    );
    assert_eq!(workspace.files.tabs.len(), 2);
    let cancelled_read = workspace.open_file("cancelled".into()).unwrap().unwrap();
    drop(cancelled_read);
    let retry_read = workspace.open_file("cancelled".into()).unwrap().unwrap();
    script
        .state
        .lock()
        .unwrap()
        .files
        .push_back(Ok(file("cancelled", "read retry", "ab")));
    settle(&mut workspace, &session, vec![retry_read]);
    assert_eq!(workspace.selected_buffer().unwrap().source(), "read retry");
}
#[test]
fn find_replace_all_is_one_shared_engine_undo_transaction() {
    let (mut workspace, script, session) = workspace();
    open(&mut workspace, &script, &session, "a", "foo foo");
    workspace.handle_input(&key(KeyCode::Char('f'), KeyModifiers::CONTROL));
    workspace.handle_input(&Event::Paste("foo".into()));
    press(&mut workspace, KeyCode::Tab);
    workspace.handle_input(&Event::Paste("界".into()));
    workspace.handle_input(&key(KeyCode::Enter, KeyModifiers::CONTROL));
    press(&mut workspace, KeyCode::Esc);
    assert_eq!(workspace.selected_buffer().unwrap().source(), "界 界");
    workspace.handle_input(&key(KeyCode::Char('z'), KeyModifiers::CONTROL));
    assert_eq!(workspace.selected_buffer().unwrap().source(), "foo foo");
}
#[test]
fn grapheme_cell_mapping_tabs_wide_combining_and_clipping_are_exact_bytes() {
    let buffer = Buffer::open(file("unicode", "\té👩‍💻界e\u{301}", "ab")).unwrap();
    for (column, byte) in [
        (0, 0),
        (3, 0),
        (4, 1),
        (5, 3),
        (6, 3),
        (7, 14),
        (8, 14),
        (9, 17),
        (10, 20),
    ] {
        assert_eq!(editor::byte_at_cell(&buffer, 0, column), byte);
    }
    let row = editor::visible_row(&buffer, 0, 6, 4, &[], false);
    assert_eq!(row.width(), 4);
    let rendered = row
        .spans
        .iter()
        .map(|s| s.content.as_ref())
        .collect::<String>();
    assert_eq!(rendered, " 界e\u{301}");
}
#[test]
fn typed_backend_language_incremental_revision_guards_and_stale_syntax_never_styles_new_source() {
    let (mut workspace, script, session) = workspace();
    open(&mut workspace, &script, &session, "a.rs", "fn main() {}\n");
    let jobs = workspace.poll(Rect::new(0, 0, 80, 24));
    settle(&mut workspace, &session, jobs);
    let syntax_job = workspace.poll(Rect::new(0, 0, 80, 24)).pop().unwrap();
    press(&mut workspace, KeyCode::Char('i'));
    workspace.handle_input(&Event::Paste("  ".into()));
    settle(&mut workspace, &session, vec![syntax_job]);
    // Backend keyword span 0..2 belongs to old source. It must not style the
    // new indentation while the incremental edit is pending.
    let tab = &workspace.files.tabs[0];
    assert!(tab.language.highlights(&tab.buffer, 0).is_empty());
    let jobs = workspace.poll(Rect::new(0, 0, 80, 24));
    settle(&mut workspace, &session, jobs);
    script
        .state
        .lock()
        .unwrap()
        .syntax_spans
        .push_back(SyntaxSpan {
            range: ByteRange { start: 2, end: 4 },
            capture: "keyword".into(),
        });
    let jobs = workspace.poll(Rect::new(0, 0, 80, 24));
    settle(&mut workspace, &session, jobs);
    let buffer = paint_buffer(&workspace, 80);
    let width = usize::from(buffer.area.width);
    let (row, column) = buffer
        .content
        .chunks_exact(width)
        .enumerate()
        .find_map(|(row, cells)| {
            cells
                .windows(12)
                .position(|window| {
                    window
                        .iter()
                        .map(|cell| cell.symbol())
                        .eq(["1", " ", "│", " ", " ", "f", "n", " ", "m", "a", "i", "n"])
                })
                .map(|column| (row, column))
        })
        .expect("rendered editor row with its line-number gutter");
    let indent = row * width + column + 3;
    assert_ne!(buffer.content[indent].fg, theme::SYNTAX_KEYWORD);
    assert_ne!(buffer.content[indent + 1].fg, theme::SYNTAX_KEYWORD);
    assert_eq!(buffer.content[indent + 2].fg, theme::SYNTAX_KEYWORD);
    assert_eq!(buffer.content[indent + 3].fg, theme::SYNTAX_KEYWORD);
    let state = script.state.lock().unwrap();
    assert_eq!(state.language_opens[0].scope.chat_id, Some(7));
    assert_eq!(
        state.language_opens[0].scope.client_epoch,
        "unique-owner-epoch"
    );
    assert_eq!(state.changes[0].document.revision, 1);
    assert_eq!(state.changes[0].next_revision, 2);
    assert_eq!(
        state.changes[0].edits[0].range,
        ByteRange { start: 0, end: 0 }
    );
    assert_eq!(state.changes[0].edits[0].text, "  ");
    let edit = editor::incremental_edit("éx", "èx");
    assert_eq!(edit.range, ByteRange { start: 0, end: 2 });
    assert_eq!(edit.text, "è");
}
#[test]
fn full_host_ack_start_uncertainty_and_cancelled_future_keep_same_operation_id() {
    let (mut workspace, script, session) = workspace();
    workspace.open(WorkbenchSection::Terminal);
    press(&mut workspace, KeyCode::F(2));
    press(&mut workspace, KeyCode::Esc);
    assert!(workspace.can_retire());
    assert!(script.state.lock().unwrap().starts.is_empty());
    press(&mut workspace, KeyCode::F(2));
    let cancelled = press(&mut workspace, KeyCode::Enter);
    assert!(press(&mut workspace, KeyCode::F(3)).jobs.is_empty());
    drop(cancelled.jobs);
    assert!(!workspace.can_retire());
    script
        .state
        .lock()
        .unwrap()
        .terminals
        .push_back(Err(TerminalCallError::Transport(ClientError::Offline)));
    let input = press(&mut workspace, KeyCode::F(3));
    settle(&mut workspace, &session, input.jobs);
    workspace.close_view();
    assert!(!workspace.can_retire());
    workspace.open(WorkbenchSection::Terminal);
    script
        .state
        .lock()
        .unwrap()
        .terminals
        .push_back(Ok(snapshot(1, 1, TerminalPhase::Running, false)));
    let input = press(&mut workspace, KeyCode::F(3));
    settle(&mut workspace, &session, input.jobs);
    let state = script.state.lock().unwrap();
    assert_eq!(state.starts.len(), 2);
    assert_eq!(state.starts[0], state.starts[1]);
    assert_eq!(
        state.starts[0].acknowledgement,
        Some(HostAccessAcknowledgement::FullHostAccess)
    );
    assert_eq!(state.starts[0].scope.chat_id, 7);
}
#[test]
fn terminal_sequence_action_retry_ctrl_c_focus_and_eof_is_not_cleanup() {
    let (mut workspace, script, session) = workspace();
    start(&mut workspace, &script, &session);
    script
        .state
        .lock()
        .unwrap()
        .terminals
        .push_back(Err(TerminalCallError::Transport(ClientError::Offline)));
    let input = workspace.handle_input(&key(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(input.consumed);
    assert_eq!(input.jobs.len(), 1);
    settle(&mut workspace, &session, input.jobs);
    assert!(
        press(&mut workspace, KeyCode::Char('x')).jobs.is_empty(),
        "uncertain command blocks new sequence"
    );
    script
        .state
        .lock()
        .unwrap()
        .terminals
        .push_back(Ok(snapshot(2, 2, TerminalPhase::Running, false)));
    let input = press(&mut workspace, KeyCode::F(3));
    settle(&mut workspace, &session, input.jobs);
    {
        let state = script.state.lock().unwrap();
        assert_eq!(state.commands[0], state.commands[1]);
        assert_eq!(
            state.commands[0].action,
            TerminalAction::Input {
                text: "\x03".into(),
                paste: false
            }
        );
    }
    script
        .state
        .lock()
        .unwrap()
        .terminals
        .push_back(Ok(snapshot(3, 3, TerminalPhase::Eof, false)));
    let input = press(&mut workspace, KeyCode::F(4));
    settle(&mut workspace, &session, input.jobs);
    assert!(!workspace.can_retire());
    workspace.close_view();
    workspace.open(WorkbenchSection::Terminal);
    script
        .state
        .lock()
        .unwrap()
        .terminals
        .push_back(Ok(snapshot(4, 3, TerminalPhase::Closed, true)));
    let jobs = workspace.poll(Rect::new(0, 0, 80, 24));
    settle(&mut workspace, &session, jobs);
    assert!(workspace.can_retire());
}
#[test]
fn captured_authority_fresh_a_b_a_and_wrong_chat_outcome_cannot_update_owner() {
    let (mut workspace, script, session) = workspace();
    workspace.open(WorkbenchSection::Terminal);
    press(&mut workspace, KeyCode::F(2));
    let job = press(&mut workspace, KeyCode::Enter).jobs.pop().unwrap();
    script
        .state
        .lock()
        .unwrap()
        .terminals
        .push_back(Ok(snapshot(1, 1, TerminalPhase::Running, false)));
    let outcome = ready(job.execute());
    let fresh = client(script.clone());
    assert_eq!(
        workspace.apply(outcome, &fresh),
        Err(ClientError::StaleContext)
    );
    assert!(!workspace.can_retire());
    script
        .state
        .lock()
        .unwrap()
        .terminals
        .push_back(Ok(snapshot(1, 1, TerminalPhase::Running, false)));
    let job = press(&mut workspace, KeyCode::F(3)).jobs.pop().unwrap();
    let mut other = Workbench::new(session.clone(), 8, "other-owner".into()).unwrap();
    assert_eq!(
        other.apply(ready(job.execute()), &session),
        Err(ClientError::StaleContext)
    );
    assert!(other.can_retire());
    assert!(!workspace.can_retire());
}
#[test]
fn rapid_terminal_typing_is_retained_ordered_and_only_sequences_after_matching_ack() {
    let (mut workspace, script, session) = workspace();
    start(&mut workspace, &script, &session);
    let first = press(&mut workspace, KeyCode::Char('a'))
        .jobs
        .pop()
        .unwrap();
    assert!(press(&mut workspace, KeyCode::Char('b')).jobs.is_empty());
    assert!(press(&mut workspace, KeyCode::Char('c')).jobs.is_empty());
    assert!(workspace.poll(Rect::new(0, 0, 80, 24)).is_empty());
    workspace.close_view();
    assert!(!workspace.can_retire());
    workspace.open(WorkbenchSection::Terminal);
    script
        .state
        .lock()
        .unwrap()
        .terminals
        .push_back(Ok(snapshot(2, 2, TerminalPhase::Running, false)));
    settle(&mut workspace, &session, vec![first]);
    // A status-only acknowledgement requires a screen read before draining
    // input, but that read must not consume another command sequence.
    script
        .state
        .lock()
        .unwrap()
        .terminals
        .push_back(Ok(snapshot(2, 2, TerminalPhase::Running, false)));
    let jobs = workspace.poll(Rect::new(0, 0, 80, 24));
    settle(&mut workspace, &session, jobs);
    assert_eq!(script.state.lock().unwrap().commands.len(), 1);
    script
        .state
        .lock()
        .unwrap()
        .terminals
        .push_back(Ok(snapshot(3, 3, TerminalPhase::Running, false)));
    let jobs = workspace.poll(Rect::new(0, 0, 80, 24));
    settle(&mut workspace, &session, jobs);
    let state = script.state.lock().unwrap();
    assert_eq!(state.commands.len(), 2);
    assert_eq!(state.commands[1].sequence, 2);
    assert_eq!(
        state.commands[1].action,
        TerminalAction::Input {
            text: "bc".into(),
            paste: false
        }
    );
}
#[test]
fn cancelled_stop_retains_exact_close_action_and_requires_backend_cleanup() {
    let (mut workspace, script, session) = workspace();
    start(&mut workspace, &script, &session);
    let cancelled = press(&mut workspace, KeyCode::F(4));
    drop(cancelled.jobs);
    workspace.close_view();
    assert!(!workspace.can_retire());
    workspace.open(WorkbenchSection::Terminal);
    script
        .state
        .lock()
        .unwrap()
        .terminals
        .push_back(Ok(snapshot(2, 2, TerminalPhase::Closed, true)));
    let input = press(&mut workspace, KeyCode::F(3));
    settle(&mut workspace, &session, input.jobs);
    assert!(workspace.can_retire());
    assert_eq!(script.state.lock().unwrap().commands[0].sequence, 1);
    assert_eq!(
        script.state.lock().unwrap().commands[0].action,
        TerminalAction::Close
    );

    let (mut workspace, script, session) = self::workspace();
    start(&mut workspace, &script, &session);
    for _ in 0..2 {
        script
            .state
            .lock()
            .unwrap()
            .terminals
            .push_back(Err(TerminalCallError::Runtime(TerminalError::NotFound)));
    }
    let stop = press(&mut workspace, KeyCode::F(4));
    settle(&mut workspace, &session, stop.jobs);
    assert!(!workspace.can_retire());
    let check = press(&mut workspace, KeyCode::F(3));
    assert_eq!(check.jobs.len(), 1);
    settle(&mut workspace, &session, check.jobs);
    assert_eq!(script.state.lock().unwrap().reads.len(), 1);
    assert!(!workspace.can_retire(), "missing is not cleanup");
    let repeat = Event::Key(KeyEvent::new_with_kind(
        KeyCode::F(4),
        KeyModifiers::NONE,
        KeyEventKind::Repeat,
    ));
    assert!(workspace.handle_input(&repeat).jobs.is_empty());
    assert!(press(&mut workspace, KeyCode::Char('y')).jobs.is_empty());
    assert!(!workspace.can_retire(), "a repeated Stop cannot arm forget");
    assert!(press(&mut workspace, KeyCode::F(4)).jobs.is_empty());
    assert!(workspace.handle_input(&repeat).jobs.is_empty());
    assert!(!workspace.can_retire(), "forget requires confirmation");
    assert!(press(&mut workspace, KeyCode::Char('y')).jobs.is_empty());
    assert!(workspace.can_retire());
}
#[test]
fn denial_is_not_start_and_mismatched_terminal_scope_never_becomes_success() {
    let (mut workspace, script, session) = workspace();
    workspace.open(WorkbenchSection::Terminal);
    press(&mut workspace, KeyCode::F(2));
    script
        .state
        .lock()
        .unwrap()
        .terminals
        .push_back(Err(TerminalCallError::Runtime(TerminalError::Unauthorized)));
    let input = press(&mut workspace, KeyCode::Enter);
    settle(&mut workspace, &session, input.jobs);
    assert!(workspace.can_retire());
    press(&mut workspace, KeyCode::F(2));
    let mut wrong = snapshot(1, 1, TerminalPhase::Running, false);
    wrong.scope.chat_id = 8;
    script.state.lock().unwrap().terminals.push_back(Ok(wrong));
    let input = press(&mut workspace, KeyCode::Enter);
    settle(&mut workspace, &session, input.jobs);
    assert!(!workspace.can_retire());
    assert!(press(&mut workspace, KeyCode::Char('x')).jobs.is_empty());
}
#[test]
fn unsupported_runtime_is_visible_not_simulated_and_additional_tab_never_auto_starts() {
    let (mut workspace, script, session) = workspace();
    workspace.open(WorkbenchSection::Terminal);
    press(&mut workspace, KeyCode::F(2));
    script
        .state
        .lock()
        .unwrap()
        .terminals
        .push_back(Err(TerminalCallError::Runtime(TerminalError::Unavailable)));
    let input = press(&mut workspace, KeyCode::Enter);
    settle(&mut workspace, &session, input.jobs);
    assert!(!workspace.can_retire());
    press(&mut workspace, KeyCode::F(5));
    assert_eq!(script.state.lock().unwrap().starts.len(), 1);
    assert!(press(&mut workspace, KeyCode::Enter).jobs.is_empty());
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    terminal
        .draw(|frame| {
            let area = frame.area();
            draw(frame, area, &workspace.projection());
        })
        .unwrap();
    let symbols = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|c| c.symbol())
        .collect::<String>();
    assert!(symbols.contains("No terminal yet."));
}
#[test]
fn terminal_modes_key_paste_resize_and_untrusted_output_are_bounded() {
    let modes = TerminalModes {
        application_cursor: true,
        application_keypad: true,
        bracketed_paste: true,
        ..Default::default()
    };
    let bytes = |event: KeyEvent| {
        let key = terminal::terminal_key(event).unwrap();
        kanto_frontend_shared::terminal::encode_key(key, modes).unwrap()
    };
    assert_eq!(
        bytes(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)),
        "\x1bOA"
    );
    assert_eq!(
        bytes(KeyEvent::new(KeyCode::Up, KeyModifiers::CONTROL)),
        "\x1b[1;5A"
    );
    let mut keypad = KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE);
    keypad.state = KeyEventState::KEYPAD;
    assert_eq!(bytes(keypad), "\x1bOr");
    assert_eq!(
        kanto_frontend_shared::terminal::fit_size(0, u16::MAX),
        TerminalSize { rows: 2, cols: 200 }
    );
    let (mut workspace, script, session) = workspace();
    start(&mut workspace, &script, &session);
    assert!(workspace
        .handle_input(&Event::Paste("\x1b]52;clipboard".into()))
        .jobs
        .is_empty());
    script
        .state
        .lock()
        .unwrap()
        .terminals
        .push_back(Ok(snapshot(2, 2, TerminalPhase::Running, false)));
    let input = workspace.handle_input(&Event::Paste("a\nb".into()));
    settle(&mut workspace, &session, input.jobs);
    assert_eq!(
        script.state.lock().unwrap().commands[0].action,
        TerminalAction::Input {
            text: "a\nb".into(),
            paste: true
        }
    );
    assert!(!crate::render::display_text("\x1b]52;\x07title")
        .chars()
        .any(char::is_control));
    // Frame cells, not ANSI streams: hostile remote strings never execute in the
    // host terminal or spill across the typed cell's one/two-cell geometry.
    let mut cells = vec![
        TerminalCell {
            text: " ".into(),
            wide: false,
            continuation: false,
            foreground: TerminalColor::Default,
            background: TerminalColor::Default,
            bold: false,
            dim: false,
            italic: false,
            underline: false,
            inverse: false
        };
        6
    ];
    cells[0].text = "\x1b]52;".into();
    cells[1].text = "界".into();
    cells[1].wide = true;
    cells[2].continuation = true;
    cells[1].foreground = TerminalColor::Rgb {
        r: 118,
        g: 211,
        b: 237,
    };
    cells[1].bold = true;
    let mut reply = snapshot(3, 2, TerminalPhase::Eof, false);
    reply.screen = Some(TerminalScreen {
        size: TerminalSize { rows: 2, cols: 6 },
        rows: vec![
            TerminalRow {
                cells: cells.clone(),
                wrapped: false,
            },
            TerminalRow {
                cells,
                wrapped: false,
            },
        ],
        cursor_row: 0,
        cursor_col: 1,
        cursor_visible: true,
        scrollback: 0,
        scrollback_available: 0,
        modes,
    });
    script.state.lock().unwrap().terminals.push_back(Ok(reply));
    let jobs = workspace.poll(Rect::new(0, 0, 80, 24));
    settle(&mut workspace, &session, jobs);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    terminal
        .draw(|frame| {
            let area = frame.area();
            draw(frame, area, &workspace.projection());
        })
        .unwrap();
    for cell in &terminal.backend().buffer().content {
        assert!(!cell.symbol().chars().any(char::is_control));
    }
    let painted = &terminal.backend().buffer()[(2, 3)];
    assert_eq!(painted.symbol(), "界");
    assert_eq!(painted.fg, ratatui::style::Color::Rgb(118, 211, 237));
    assert!(painted.modifier.contains(ratatui::style::Modifier::BOLD));
}

#[test]
fn vim_modes_visual_selection_and_local_register_are_retained_per_file_and_chat_owner() {
    let (mut workspace, script, session) = workspace();
    open(&mut workspace, &script, &session, "one", "e\u{301}👩‍💻界");
    let first = workspace.files.tabs[0].id;
    assert!(painted(&workspace, 80).contains("NORMAL"));
    press(&mut workspace, KeyCode::Char('v'));
    press(&mut workspace, KeyCode::Char('l'));
    let selection = workspace.selected_buffer().unwrap().selections().to_vec();
    assert!(painted(&workspace, 80).contains("VISUAL"));
    open(&mut workspace, &script, &session, "two", "second");
    press(&mut workspace, KeyCode::Char('i'));
    workspace.handle_input(&Event::Paste("local ".into()));
    workspace.handle_input(&key(KeyCode::Tab, KeyModifiers::CONTROL));
    assert_eq!(workspace.files.tabs[workspace.files.selected].id, first);
    assert_eq!(
        workspace.selected_buffer().unwrap().selections(),
        selection.as_slice()
    );
    workspace.close_view();
    workspace.open(WorkbenchSection::Editor);
    assert!(painted(&workspace, 80).contains("VISUAL"));
    let yank = press(&mut workspace, KeyCode::Char('y'));
    assert!(
        yank.copy.is_none(),
        "Vim yank never requests the system clipboard"
    );
    workspace.handle_input(&key(KeyCode::Tab, KeyModifiers::CONTROL));
    assert!(painted(&workspace, 80).contains("INSERT"));
    press(&mut workspace, KeyCode::Esc);
    let source = workspace.selected_buffer().unwrap().source();
    press(&mut workspace, KeyCode::Char('p'));
    assert_eq!(
        workspace.selected_buffer().unwrap().source(),
        source,
        "register belongs to the retained tab"
    );
    workspace.handle_input(&key(KeyCode::Tab, KeyModifiers::CONTROL));
    press(&mut workspace, KeyCode::Char('p'));
    assert_eq!(
        workspace.selected_buffer().unwrap().source(),
        "e\u{301}e\u{301}👩‍💻👩‍💻界"
    );
    let other = Workbench::new(session, 8, "other-chat".into()).unwrap();
    assert!(other.selected_buffer().is_none());
    assert_eq!(workspace.files.tabs[0].id, first);
}

#[test]
fn vim_search_path_and_command_forms_precede_modal_and_file_switch_grammar() {
    let (mut workspace, script, session) = workspace();
    open(&mut workspace, &script, &session, "one", "ivy ivy");
    open(&mut workspace, &script, &session, "two", "untouched");
    workspace.handle_input(&key(KeyCode::Tab, KeyModifiers::CONTROL));
    workspace.handle_input(&key(KeyCode::Char('f'), KeyModifiers::CONTROL));
    workspace.handle_input(&Event::Paste("ivy".into()));
    press(&mut workspace, KeyCode::Enter);
    workspace.handle_input(&key(KeyCode::Tab, KeyModifiers::CONTROL));
    assert_eq!(workspace.selected_buffer().unwrap().target.path, "one");
    press(&mut workspace, KeyCode::Esc);
    assert_eq!(workspace.selected_buffer().unwrap().source(), "ivy ivy");
    press(&mut workspace, KeyCode::Char('i'));
    workspace.handle_input(&Event::Paste("界".into()));
    assert_eq!(workspace.selected_buffer().unwrap().source(), "界 ivy");
    press(&mut workspace, KeyCode::Esc);
    press(&mut workspace, KeyCode::F(7));
    workspace.handle_input(&key(KeyCode::Char('e'), KeyModifiers::CONTROL));
    workspace.handle_input(&Event::Paste("three".into()));
    script
        .state
        .lock()
        .unwrap()
        .files
        .push_back(Ok(file("three", "new source", "ab")));
    let input = press(&mut workspace, KeyCode::Enter);
    settle(&mut workspace, &session, input.jobs);
    assert_eq!(workspace.selected_buffer().unwrap().target.path, "three");
    assert!(painted(&workspace, 80).contains("NORMAL"));
    for c in ":q!".chars() {
        press(&mut workspace, KeyCode::Char(c));
    }
    assert!(press(&mut workspace, KeyCode::Enter).jobs.is_empty());
    assert!(workspace
        .files
        .message
        .contains("Unsupported editor command"));
    assert_eq!(workspace.files.tabs.len(), 3);
    for c in ":q".chars() {
        press(&mut workspace, KeyCode::Char(c));
    }
    press(&mut workspace, KeyCode::Enter);
    assert_eq!(workspace.files.tabs.len(), 2, ":q closes only a clean tab");
    workspace.open_file("one".into()).unwrap();
    for c in ":q".chars() {
        press(&mut workspace, KeyCode::Char(c));
    }
    press(&mut workspace, KeyCode::Enter);
    assert_eq!(workspace.files.tabs.len(), 2, "dirty tab is retained");
}

#[test]
fn vim_save_unknown_custody_blocks_modal_insert_replace_and_preserves_visible_state() {
    let (mut workspace, script, session) = workspace();
    open(&mut workspace, &script, &session, "a.rs", "abc");
    press(&mut workspace, KeyCode::Char('A'));
    press(&mut workspace, KeyCode::Char('!'));
    press(&mut workspace, KeyCode::Esc);
    for c in ":w".chars() {
        press(&mut workspace, KeyCode::Char(c));
    }
    let job = press(&mut workspace, KeyCode::Enter).jobs.pop().unwrap();
    assert!(painted(&workspace, 80).contains("Modified"));
    press(&mut workspace, KeyCode::Char('x'));
    script
        .state
        .lock()
        .unwrap()
        .saves
        .push_back(Err(ClientError::Offline));
    settle(&mut workspace, &session, vec![job]);
    for c in "ixudp".chars() {
        press(&mut workspace, KeyCode::Char(c));
    }
    assert!(painted(&workspace, 80).contains("The file may not have saved."));
    workspace.handle_input(&key(KeyCode::Char('r'), KeyModifiers::CONTROL));
    workspace.handle_input(&key(KeyCode::Char('f'), KeyModifiers::CONTROL));
    workspace.handle_input(&Event::Paste("abc".into()));
    press(&mut workspace, KeyCode::Tab);
    workspace.handle_input(&Event::Paste("bad".into()));
    workspace.handle_input(&key(KeyCode::Enter, KeyModifiers::CONTROL));
    press(&mut workspace, KeyCode::Esc);
    assert_eq!(workspace.selected_buffer().unwrap().source(), "abc!");
    assert_eq!(script.state.lock().unwrap().save_requests.len(), 1);
    assert!(workspace.close_file().is_err());
    script
        .state
        .lock()
        .unwrap()
        .files
        .push_back(Ok(file("a.rs", "abc!", "cd")));
    let input = press(&mut workspace, KeyCode::F(3));
    settle(&mut workspace, &session, input.jobs);
    assert!(workspace.can_retire());
    press(&mut workspace, KeyCode::Char('u'));
    assert_eq!(workspace.selected_buffer().unwrap().source(), "abc");
    assert!(workspace.selected_buffer().unwrap().dirty());
    assert_eq!(script.state.lock().unwrap().save_requests.len(), 1);
}

#[test]
fn vim_editor_status_tabs_unicode_cursor_and_no_color_survive_tiny_geometry() {
    let (mut workspace, script, session) = workspace();
    open(
        &mut workspace,
        &script,
        &session,
        "src/日本.rs",
        "\t界e\u{301}👩‍💻\r\n",
    );
    press(&mut workspace, KeyCode::Char('v'));
    press(&mut workspace, KeyCode::Char('l'));
    let source = workspace.selected_buffer().unwrap().source();
    for (width, height) in [(120, 30), (80, 24), (36, 12), (13, 7), (3, 3), (1, 1)] {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| {
                let mut projection = workspace.projection();
                projection.no_color = true;
                let area = frame.area();
                draw(frame, area, &projection);
            })
            .unwrap();
        for cell in &terminal.backend().buffer().content {
            assert_eq!(cell.fg, ratatui::style::Color::Reset);
            assert_eq!(cell.bg, ratatui::style::Color::Reset);
            assert!(!cell.symbol().chars().any(char::is_control));
        }
    }
    assert_eq!(workspace.selected_buffer().unwrap().source(), source);
    assert!(painted(&workspace, 100).contains("VISUAL"));
    let copied = workspace.handle_input(&key(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert_eq!(copied.copy.as_deref(), Some("\t界"));
}

#[test]
fn composing_file_cannot_retire_close_or_discard_its_retained_buffer() {
    let (mut workspace, script, session) = workspace();
    open(&mut workspace, &script, &session, "ime", "saved");
    press(&mut workspace, KeyCode::Char('i'));
    workspace.files.tabs[0].buffer.start_composition();
    workspace.files.tabs[0]
        .buffer
        .update_composition("日本".into());
    assert!(!workspace.can_retire());
    assert!(workspace.close_file().is_err());
    workspace.handle_input(&key(KeyCode::F(8), KeyModifiers::CONTROL));
    press(&mut workspace, KeyCode::Esc);
    assert_eq!(workspace.files.tabs[0].buffer.preedit(), "日本");
    assert!(painted(&workspace, 80).contains("INSERT"));
    workspace.close_view();
    workspace.open(WorkbenchSection::Editor);
    workspace.files.tabs[0]
        .buffer
        .commit_composition("日本")
        .unwrap();
    assert_eq!(workspace.selected_buffer().unwrap().source(), "日本saved");
    workspace.handle_input(&key(KeyCode::Char('z'), KeyModifiers::CONTROL));
    assert_eq!(workspace.selected_buffer().unwrap().source(), "saved");
}

impl<C> Workbench<C> {
    pub fn seed_retained_editor_file(&mut self, file: FileSnapshot) {
        let files::FileRequest::Open { id, target } = self
            .files
            .begin_open(
                file.target.project_directory_id.clone(),
                file.target.path.clone(),
            )
            .unwrap()
            .unwrap()
        else {
            panic!("open")
        };
        self.files
            .apply(files::FileReply::Open {
                id,
                target,
                result: Ok(file),
            })
            .unwrap();
    }
    pub fn fixture_retained_buffer(&mut self, index: usize) -> &mut Buffer {
        &mut self.files.tabs[index].buffer
    }
    pub fn fixture_retained_mode(&self, index: usize) -> &str {
        self.files.tabs[index].modal.label()
    }
}
