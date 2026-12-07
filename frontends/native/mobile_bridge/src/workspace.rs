//! Phone tools use the same authorized project, editor, terminal and worker calls as the web.
use crate::{
    api::*,
    machines::{self, describe},
};
use kanto_client::{
    connection::{ClientError, RuntimeConnection},
    conversations::ConversationConnection,
    iroh::IrohConnection,
    project_editor::EditorConnection,
    project_files::ProjectFilesConnection,
    projects::ProjectConnection,
    terminal::{TerminalCallError, TerminalConnection},
};
use kanto_contracts::conversations::{
    sessions::ChatRuntimeSelection, transcript::TranscriptRequest,
};
use kanto_contracts::projects::{
    editor::*, file_tree::*, terminal::*, ProjectDirectory, ProjectSelection,
};
use kanto_contracts::runs::workers::{Worker, WorkerTree};
use kanto_frontend_shared::presentation::subagent_bar::{bar_agents, bar_label, BarAgent};

use kanto_frontend_shared::terminal::valid_paste;

pub(crate) async fn chat_project(
    connection: &impl ConversationConnection,
    chat_id: i64,
) -> Result<ProjectSelection, String> {
    connection
        .transcript_page(TranscriptRequest {
            chat_id,
            before: None,
            through: 0,
            limit: 1,
        })
        .await
        .map_err(describe)?
        .project
        .ok_or_else(|| "Couldn't read the chat's project.".to_owned())
}

async fn project_directory(
    connection: &impl ConversationConnection,
    chat_id: i64,
) -> Result<ProjectDirectory, String> {
    chat_project(connection, chat_id)
        .await?
        .directory
        .ok_or_else(|| "Open a project to use the terminal and editor.".to_owned())
}

pub(crate) async fn ready(machine_id: String, chat_id: i64) -> Result<bool, String> {
    let connection = machines::connection(&machine_id)?;
    Ok(chat_project(&connection, chat_id)
        .await?
        .directory
        .is_some())
}

fn git_scope(
    runtime_id: String,
    project_directory_id: String,
    chat_id: i64,
) -> kanto_contracts::projects::git::GitScope {
    kanto_contracts::projects::git::GitScope {
        runtime_id,
        project_directory_id,
        chat_id: Some(chat_id),
    }
}

pub(crate) async fn checkout(machine_id: String, chat_id: i64) -> Result<PhoneCheckout, String> {
    use kanto_client::projects::git::GitConnection;
    use kanto_contracts::projects::git::{context::GitHeadState, *};
    let connection = machines::connection(&machine_id)?;
    let directory = project_directory(&connection, chat_id).await?;
    let runtime = machines::runtime_id(&machine_id, &connection).await?;
    let scope = git_scope(runtime.clone(), directory.id.clone(), chat_id);
    let query = |query| GitQueryRequest {
        scope: scope.clone(),
        query,
        expected_state: None,
    };
    let GitQueryResult::Context(context) = connection
        .git_query(query(GitQuery::Context))
        .await
        .map_err(describe)?
    else {
        return Err("Branch details are unavailable.".into());
    };
    let GitQueryResult::Worktrees {
        worktrees: trees, ..
    } = connection
        .git_query(query(GitQuery::Worktrees))
        .await
        .map_err(describe)?
    else {
        return Err("Worktrees are unavailable.".into());
    };
    let pinned = connection
        .load_chat_runtime(chat_id)
        .await
        .map_err(describe)?
        .is_some_and(|runtime| runtime.worktree.is_some());
    let worktrees: Vec<PhoneWorktree> = trees
        .into_iter()
        .map(|tree| PhoneWorktree {
            path: tree.path,
            branch: tree.branch,
            main: tree.main,
            changed_files: tree.changed_files,
        })
        .collect();
    Ok(PhoneCheckout {
        agent_picks: agent_picks(pinned, &worktrees, &directory.path),
        branch: match context.head {
            GitHeadState::Attached { reference, .. } | GitHeadState::Unborn { reference } => {
                reference
                    .strip_prefix("refs/heads/")
                    .unwrap_or(&reference)
                    .to_owned()
            }
            GitHeadState::Detached { .. } => "Detached HEAD".into(),
            GitHeadState::Unavailable => return Err("Branch details are unavailable.".into()),
        },
        path: directory.path,
        branches: context.local_branches.map(|branches| {
            branches
                .into_iter()
                .filter_map(|r| {
                    r.name.strip_prefix("refs/heads/").map(|name| PhoneBranch {
                        name: name.into(),
                        object_id: r.object_id,
                        runtime_id: runtime.clone(),
                        directory_id: directory.id.clone(),
                    })
                })
                .collect()
        }),
        worktrees,
        directory_id: directory.id,
    })
}

/// Agent picks is the main checkout with no worktree pinned for the chat's sends.
fn agent_picks(pinned: bool, worktrees: &[PhoneWorktree], path: &str) -> bool {
    !pinned
        && worktrees
            .iter()
            .find(|tree| tree.main)
            .is_none_or(|tree| tree.path == path)
}

pub(crate) async fn select_checkout(
    machine_id: String,
    chat_id: i64,
    directory_id: String,
    branch: Option<PhoneBranch>,
    worktree: Option<String>,
    stash: bool,
) -> Result<Option<PhoneCheckoutIssue>, String> {
    use kanto_client::projects::git::GitConnection;
    use kanto_contracts::projects::git::{context::GitHeadState, *};
    let connection = machines::connection(&machine_id)?;
    match (branch, worktree) {
        (None, None) => {
            let choices = checkout(machine_id.clone(), chat_id).await?;
            if choices.directory_id != directory_id {
                return Err("The project changed. Open the picker again.".into());
            }
            // Agent picks: the chat's sends name no worktree and start in the main checkout.
            if let Some(runtime) = connection
                .load_chat_runtime(chat_id)
                .await
                .map_err(describe)?
                .filter(|runtime| runtime.worktree.is_some())
            {
                connection
                    .save_chat_runtime(ChatRuntimeSelection {
                        access_scope: None,
                        worktree: None,
                        ..runtime
                    })
                    .await
                    .map_err(describe)?;
            }
            match choices.worktrees.into_iter().find(|tree| tree.main) {
                Some(main) if main.path != choices.path => match connection
                    .open_project(
                        kanto_contracts::projects::ProjectTarget::Directory(main.path),
                        Some(chat_id),
                    )
                    .await
                {
                    Ok(_) => Ok(None),
                    Err(error) => checkout_error(error),
                },
                _ => Ok(None),
            }
        }
        (None, Some(path)) => {
            let choices = checkout(machine_id.clone(), chat_id).await?;
            if choices.directory_id != directory_id
                || !choices.worktrees.iter().any(|tree| tree.path == path)
            {
                return Err("The worktree changed. Open the picker again.".into());
            }
            match connection
                .open_project(
                    kanto_contracts::projects::ProjectTarget::Directory(path),
                    Some(chat_id),
                )
                .await
            {
                Ok(_) => Ok(None),
                Err(error) => checkout_error(error),
            }
        }
        (Some(branch), None) => {
            let project = project_directory(&connection, chat_id).await?;
            if project.id != directory_id {
                return Err("The project changed. Open the picker again.".into());
            }
            let runtime = machines::runtime_id(&machine_id, &connection).await?;
            if branch.runtime_id != runtime || branch.directory_id != project.id {
                return Err("The project changed. Open the picker again.".into());
            }
            let scope = git_scope(runtime, project.id, chat_id);
            let (name, object_id) = (branch.name.clone(), branch.object_id.clone());
            // The stash includes untracked files and stays when the switch fails.
            let operation = if stash {
                GitOperation::SwitchBranchWithStash {
                    branch: name,
                    object_id,
                }
            } else {
                GitOperation::SwitchBranch {
                    branch: name,
                    object_id,
                }
            };
            let preview = connection
                .git_preview(GitPreviewRequest {
                    scope: scope.clone(),
                    operation: operation.clone(),
                })
                .await
                .map_err(describe)?;
            let result = connection
                .git_apply(GitApplyRequest {
                    request_id: preview.request_id,
                    scope: scope.clone(),
                    operation,
                    expected_state: preview.expected_state,
                })
                .await;
            let notice = match result {
                Ok(GitApplyResult::Applied { .. }) => None,
                Ok(GitApplyResult::Recorded { operation }) => match operation.state {
                    GitOperationState::Succeeded => {
                        (operation.message == SWITCH_MISMATCH).then_some(operation.message)
                    }
                    _ => {
                        return Ok(Some(checkout_issue(
                            operation.message,
                            operation.state != GitOperationState::Failed,
                            false,
                        )))
                    }
                },
                Ok(GitApplyResult::Uncertain { message }) => {
                    return Ok(Some(checkout_issue(message, true, false)))
                }
                Err(error) => return checkout_error(error),
            };
            let current = connection
                .git_query(GitQueryRequest {
                    scope,
                    query: GitQuery::Context,
                    expected_state: None,
                })
                .await;
            // A later refresh cannot erase a mismatch already observed by the backend.
            if let Some(notice) = notice {
                return Ok(Some(checkout_issue(notice, false, true)));
            }
            let reference = format!("refs/heads/{}", branch.name);
            match current {
                Ok(GitQueryResult::Context(context)) => {
                    let mismatch = !matches!(context.head, GitHeadState::Attached { reference: actual, object_id } if actual == reference && object_id == branch.object_id);
                    Ok(mismatch.then(|| checkout_issue(SWITCH_MISMATCH.into(), false, true)))
                }
                _ => Ok(Some(checkout_issue(
                    "Git switched, but the checkout could not be refreshed.".into(),
                    false,
                    true,
                ))),
            }
        }
        (Some(_), Some(_)) => Err("Choose one branch or worktree.".into()),
    }
}

fn checkout_issue(message: String, uncertain: bool, confirmed: bool) -> PhoneCheckoutIssue {
    PhoneCheckoutIssue {
        message,
        uncertain,
        confirmed,
    }
}

fn checkout_error(error: ClientError) -> Result<Option<PhoneCheckoutIssue>, String> {
    match error {
        // The request may have reached the machine even without a usable reply.
        ClientError::Offline
        | ClientError::InvalidResponse
        | ClientError::ResponseTooLarge
        | ClientError::Rejected(500..=599) => {
            Ok(Some(checkout_issue(describe(error), true, false)))
        }
        _ => Err(describe(error)),
    }
}

pub(crate) async fn files(
    machine_id: String,
    chat_id: i64,
    path: String,
    cursor: Option<String>,
) -> Result<PhoneDirectory, String> {
    let connection = machines::connection(&machine_id)?;
    let project = project_directory(&connection, chat_id).await?;
    let cursor = cursor
        .map(|cursor| {
            if cursor.len() > 32 * 1024 {
                return Err(describe(ClientError::InvalidRequest));
            }
            serde_json::from_str(&cursor).map_err(|_| describe(ClientError::InvalidRequest))
        })
        .transpose()?;
    let listing = connection
        .list_directory(ListDirectory {
            target: DirectoryTarget {
                project_directory_id: project.id,
                path,
            },
            cursor,
            limit: MAX_PAGE_ENTRIES,
        })
        .await
        .map_err(describe)?;
    let DirectoryListing::Page(page) = listing else {
        return Err("The folder changed. Open it again.".into());
    };
    let truncated =
        page.scan_truncated || page.skipped_non_utf8 > 0 || page.skipped_unsafe_names > 0;
    let entries = page
        .entries
        .into_iter()
        .filter_map(|entry| match entry.kind {
            EntryKind::Directory | EntryKind::File => Some(PhoneFileEntry {
                name: entry.name,
                directory: entry.kind == EntryKind::Directory,
            }),
            _ => None,
        })
        .collect();
    let next_cursor = page
        .next_cursor
        .map(|cursor| serde_json::to_string(&cursor))
        .transpose()
        .map_err(describe)?;
    Ok(PhoneDirectory {
        entries,
        truncated,
        next_cursor,
    })
}

pub(crate) async fn open_file(
    machine_id: String,
    chat_id: i64,
    path: String,
) -> Result<PhoneFile, String> {
    let connection = machines::connection(&machine_id)?;
    let id = project_directory(&connection, chat_id).await?.id;
    let file = connection
        .open_file(FileTarget {
            project_directory_id: id,
            path,
        })
        .await
        .map_err(describe)?;
    Ok(PhoneFile {
        directory_id: file.target.project_directory_id,
        path: file.target.path,
        revision: file.revision.0,
        content: file.content,
    })
}

pub(crate) async fn save_file(
    machine_id: String,
    chat_id: i64,
    file: PhoneFile,
) -> Result<Option<PhoneFile>, String> {
    let connection = machines::connection(&machine_id)?;
    let id = project_directory(&connection, chat_id).await?.id;
    if id != file.directory_id {
        return Err("The chat's project changed. Your unsaved text is still in the editor.".into());
    }
    match connection
        .save_file(SaveFile {
            target: FileTarget {
                project_directory_id: id,
                path: file.path,
            },
            expected_revision: FileRevision(file.revision),
            content: file.content,
        })
        .await
        .map_err(describe)?
    {
        SaveOutcome::Saved { file } => Ok(Some(PhoneFile {
            directory_id: file.target.project_directory_id,
            path: file.target.path,
            revision: file.revision.0,
            content: file.content,
        })),
        SaveOutcome::Conflict { .. } => Ok(None),
    }
}

fn terminal_error(error: TerminalCallError) -> PhoneTerminalError {
    match error {
        TerminalCallError::Runtime(TerminalError::NotFound | TerminalError::StaleScope) => {
            PhoneTerminalError::Missing
        }
        TerminalCallError::Runtime(TerminalError::Busy) => PhoneTerminalError::Busy,
        error if error.definitely_not_run() => PhoneTerminalError::Refused,
        _ => PhoneTerminalError::Unknown,
    }
}

pub(crate) async fn resolve_terminal_scope(
    machine_id: String,
    chat_id: i64,
) -> Result<PhoneTerminalScope, String> {
    let connection = machines::connection(&machine_id)?;
    let runtime_id = machines::runtime_id(&machine_id, &connection).await?;
    let directory = project_directory(&connection, chat_id).await?;
    Ok(PhoneTerminalScope {
        runtime_id,
        directory_id: directory.id,
        chat_id,
    })
}

pub(crate) async fn start_terminal(
    machine_id: String,
    scope: PhoneTerminalScope,
    operation_id: String,
    cols: u16,
    rows: u16,
    full_host_access: bool,
) -> Result<PhoneTerminalView, PhoneTerminalError> {
    let connection = machines::connection(&machine_id).map_err(|_| PhoneTerminalError::Refused)?;
    let snapshot = connection
        .start_terminal(StartTerminal {
            scope: terminal_scope(scope),
            operation_id,
            acknowledgement: full_host_access.then_some(HostAccessAcknowledgement::FullHostAccess),
            size: TerminalSize { rows, cols },
        })
        .await
        .map_err(terminal_error)?;
    Ok(terminal_view(snapshot))
}

pub(crate) async fn read_terminal(
    machine_id: String,
    scope: PhoneTerminalScope,
    session_id: String,
    after_revision: Option<u64>,
) -> Result<PhoneTerminalView, PhoneTerminalError> {
    let connection = machines::connection(&machine_id).map_err(|_| PhoneTerminalError::Refused)?;
    let snapshot = connection
        .read_terminal(ReadTerminal {
            scope: terminal_scope(scope),
            session_id,
            after_revision,
            scrollback: 0,
        })
        .await
        .map_err(terminal_error)?;
    Ok(terminal_view(snapshot))
}

fn terminal_scope(scope: PhoneTerminalScope) -> TerminalScope {
    TerminalScope {
        runtime_id: scope.runtime_id,
        project_directory_id: scope.directory_id,
        chat_id: scope.chat_id,
    }
}

pub(crate) async fn terminal_input(
    machine_id: String,
    scope: PhoneTerminalScope,
    session_id: String,
    sequence: u64,
    text: String,
    close: bool,
    paste: bool,
) -> Result<PhoneTerminalView, PhoneTerminalError> {
    let action = if close {
        TerminalAction::Close
    } else {
        if text.is_empty() || text.len() > MAX_INPUT_BYTES || (paste && !valid_paste(&text)) {
            return Err(PhoneTerminalError::Refused);
        }
        TerminalAction::Input { text, paste }
    };
    command_terminal(machine_id, scope, session_id, sequence, action).await
}

pub(crate) async fn resize_terminal(
    machine_id: String,
    scope: PhoneTerminalScope,
    session_id: String,
    sequence: u64,
    cols: u16,
    rows: u16,
) -> Result<PhoneTerminalView, PhoneTerminalError> {
    command_terminal(
        machine_id,
        scope,
        session_id,
        sequence,
        TerminalAction::Resize {
            size: TerminalSize { rows, cols },
        },
    )
    .await
}

async fn command_terminal(
    machine_id: String,
    scope: PhoneTerminalScope,
    session_id: String,
    sequence: u64,
    action: TerminalAction,
) -> Result<PhoneTerminalView, PhoneTerminalError> {
    let connection = machines::connection(&machine_id).map_err(|_| PhoneTerminalError::Refused)?;
    let snapshot = connection
        .command_terminal(TerminalCommand {
            scope: terminal_scope(scope),
            session_id,
            sequence,
            action,
        })
        .await
        .map_err(terminal_error)?;
    Ok(terminal_view(snapshot))
}

fn terminal_color(color: TerminalColor) -> Option<u32> {
    match color {
        TerminalColor::Default => None,
        TerminalColor::Rgb { r, g, b } => {
            Some(0xff000000 | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b))
        }
        TerminalColor::Indexed { index } => {
            const ANSI: [u32; 16] = [
                0x181818, 0xcd3131, 0x6a9955, 0xdcdcaa, 0x569cd6, 0xc586c0, 0x4ec9b0, 0xe5e5e5,
                0x666666, 0xf14c4c, 0x73c991, 0xf5d08b, 0x6cb6ff, 0xd7a0dd, 0x9cdcfe, 0xffffff,
            ];
            let rgb = match index {
                0..=15 => ANSI[index as usize],
                16..=231 => {
                    let n = u32::from(index - 16);
                    let component = |v| if v == 0 { 0 } else { 55 + 40 * v };
                    (component(n / 36) << 16) | (component(n / 6 % 6) << 8) | component(n % 6)
                }
                _ => {
                    let v = 8 + 10 * u32::from(index - 232);
                    (v << 16) | (v << 8) | v
                }
            };
            Some(0xff000000 | rgb)
        }
    }
}

fn terminal_view(snapshot: TerminalSnapshot) -> PhoneTerminalView {
    let running = matches!(
        snapshot.status.phase,
        TerminalPhase::Starting | TerminalPhase::Running
    );
    let detail = match snapshot.status.phase {
        TerminalPhase::Exited => Some(match snapshot.status.exit_code {
            Some(code) => format!("Exited · exit {code}"),
            None => "Exited".into(),
        }),
        TerminalPhase::Closed => Some("Stopped".into()),
        TerminalPhase::Failed => Some("Failed".into()),
        TerminalPhase::OutputLimit => Some("Output limit reached".into()),
        TerminalPhase::TimedOut => Some("Session deadline reached".into()),
        TerminalPhase::Revoked => Some("Authority revoked".into()),
        TerminalPhase::Starting
        | TerminalPhase::Running
        | TerminalPhase::Closing
        | TerminalPhase::Eof => None,
    };
    let (rows, cursor_row, cursor_col, cursor_visible, modes) = snapshot
        .screen
        .map(|screen| {
            (
                screen
                    .rows
                    .into_iter()
                    .map(|row| {
                        row.cells
                            .into_iter()
                            .map(|cell| PhoneTerminalCell {
                                text: cell.text,
                                wide: cell.wide,
                                continuation: cell.continuation,
                                foreground: terminal_color(cell.foreground),
                                background: terminal_color(cell.background),
                                bold: cell.bold,
                                dim: cell.dim,
                                italic: cell.italic,
                                underline: cell.underline,
                                inverse: cell.inverse,
                            })
                            .collect()
                    })
                    .collect(),
                screen.cursor_row,
                screen.cursor_col,
                screen.cursor_visible,
                screen.modes,
            )
        })
        .unwrap_or_default();
    PhoneTerminalView {
        session_id: snapshot.session_id,
        next_sequence: snapshot.next_sequence,
        running,
        detail,
        rows,
        cursor_visible,
        cursor_row,
        cursor_col,
        scope: PhoneTerminalScope {
            runtime_id: snapshot.scope.runtime_id,
            directory_id: snapshot.scope.project_directory_id,
            chat_id: snapshot.scope.chat_id,
        },
        revision: snapshot.revision,
        cleanup_confirmed: snapshot.status.cleanup_confirmed,
        failed: snapshot.status.phase == TerminalPhase::Failed,
        application_cursor: modes.application_cursor,
        application_keypad: modes.application_keypad,
    }
}

pub(crate) async fn subagent_bar(
    machine_id: String,
    chat_id: i64,
    viewing_worker_chat: Option<i64>,
) -> Result<PhoneSubagentBar, String> {
    let connection = machines::connection(&machine_id)?;
    let tree = connection.workers(chat_id).await.map_err(describe)?;
    Ok(phone_bar(&tree, viewing_worker_chat))
}

fn phone_bar(tree: &WorkerTree, viewing_worker_chat: Option<i64>) -> PhoneSubagentBar {
    let agents = bar_agents(tree);
    let viewing = viewing_worker_chat.and_then(|chat_id| {
        tree.workers
            .iter()
            .find(|worker| worker.chat_id == chat_id && worker.parent_run_id.is_some())
            .map(|worker| BarAgent {
                chat_id,
                run_id: worker.run_id.clone(),
                name: worker.name.clone(),
                task: String::new(),
                live: worker.status.is_active(),
            })
    });
    PhoneSubagentBar {
        label: bar_label(&agents, viewing.as_ref()),
        agents: agents
            .into_iter()
            .map(|agent| PhoneBarAgent {
                chat_id: agent.chat_id,
                name: agent.name,
                task: agent.task,
                live: agent.live,
            })
            .collect(),
    }
}

pub(crate) async fn subagents(
    machine_id: String,
    chat_id: i64,
) -> Result<Option<PhoneWorkers>, String> {
    let connection = machines::connection(&machine_id)?;
    let tree = match connection.workers(chat_id).await {
        Ok(tree) => tree,
        Err(ClientError::Offline | ClientError::Rejected(429 | 502 | 503 | 504)) => {
            return Ok(None);
        }
        Err(error) => return Err(describe(error)),
    };
    Ok(Some(PhoneWorkers {
        root_chat_id: tree.root_chat_id,
        workers: tree
            .workers
            .into_iter()
            .filter(|worker| worker.parent_run_id.is_some())
            .map(phone_worker)
            .collect(),
        more: tree.more,
    }))
}

fn phone_worker(worker: Worker) -> PhoneWorker {
    PhoneWorker {
        run_id: worker.run_id,
        chat_id: worker.chat_id,
        name: worker.name,
        assignment: worker.assignment,
        model: worker.model_id,
        status: status(worker.status),
        active: worker.status.is_active(),
        error: worker.error,
        created_at: worker.created_at,
        started_at: worker.started_at,
        ended_at: worker.ended_at,
    }
}

fn status(status: kanto_contracts::runs::RunLifecycleState) -> PhoneWorkerStatus {
    use kanto_contracts::runs::RunLifecycleState::*;
    match status {
        Queued => PhoneWorkerStatus::Queued,
        Running => PhoneWorkerStatus::Running,
        Cancelling => PhoneWorkerStatus::Stopping,
        Completed => PhoneWorkerStatus::Done,
        Failed => PhoneWorkerStatus::Failed,
        Cancelled => PhoneWorkerStatus::Stopped,
        Interrupted => PhoneWorkerStatus::Interrupted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_picks_is_the_main_checkout_with_nothing_pinned() {
        let tree = |path: &str, main| PhoneWorktree {
            path: path.into(),
            branch: Some("main".into()),
            main,
            changed_files: None,
        };
        let trees = [tree("/p", true), tree("/p/.kanto/worktrees/topic", false)];
        assert!(agent_picks(false, &trees, "/p"));
        assert!(!agent_picks(true, &trees, "/p"));
        assert!(!agent_picks(false, &trees, "/p/.kanto/worktrees/topic"));
        assert!(agent_picks(false, &[], "/p"));
    }

    #[test]
    fn worker_timing_preserves_recorded_seconds_and_unknowns() {
        use kanto_contracts::runs::{RunLifecycleState::*, RunPhase};
        for (status, phase, created, started, ended) in [
            (
                Running,
                RunPhase::Tool,
                Some(1_700_000_000),
                Some(1_700_000_002),
                None,
            ),
            (
                Completed,
                RunPhase::Terminal,
                Some(946_684_800),
                Some(946_684_802),
                Some(946_684_807),
            ),
            (Queued, RunPhase::Queued, None, None, None),
        ] {
            let worker = phone_worker(Worker {
                run_id: "worker".into(),
                root_run_id: "root".into(),
                chat_id: 2,
                parent_run_id: Some("root".into()),
                depth: 1,
                agent_id: None,
                name: String::new(),
                bot_id: None,
                provider_id: None,
                model_id: None,
                status,
                phase,
                created_at: created,
                started_at: started,
                ended_at: ended,
                assignment: String::new(),
                assignment_truncated: false,
                error: None,
            });
            assert_eq!(
                (worker.created_at, worker.started_at, worker.ended_at),
                (created, started, ended)
            );
        }
    }

    #[test]
    fn bar_names_the_worker_even_after_it_finishes() {
        use kanto_contracts::runs::{RunLifecycleState::*, RunPhase};
        let mut tree = WorkerTree {
            workers: vec![Worker {
                run_id: "child".into(),
                root_run_id: "root".into(),
                chat_id: 2,
                parent_run_id: Some("root".into()),
                depth: 1,
                agent_id: None,
                name: "Sisyphus".into(),
                bot_id: None,
                provider_id: None,
                model_id: None,
                status: Running,
                phase: RunPhase::Tool,
                created_at: None,
                started_at: None,
                ended_at: None,
                assignment: "Compare the source evidence".into(),
                assignment_truncated: false,
                error: None,
            }],
            ..WorkerTree::default()
        };
        assert_eq!(
            phone_bar(&tree, None).label,
            "Sisyphus · Compare the source evidence"
        );
        tree.workers[0].status = Completed;
        assert!(phone_bar(&tree, None).agents.is_empty());
        assert_eq!(phone_bar(&tree, Some(2)).label, "Talking to Sisyphus");
    }

    fn snapshot(phase: TerminalPhase, exit_code: Option<u32>) -> TerminalSnapshot {
        TerminalSnapshot {
            scope: TerminalScope {
                runtime_id: "machine".into(),
                project_directory_id: "project".into(),
                chat_id: 1,
            },
            session_id: "terminal".into(),
            revision: 1,
            next_sequence: 1,
            screen: None,
            status: TerminalStatus {
                phase,
                exit_code,
                signal: Some("SIGTERM".into()),
                cleanup_confirmed: true,
                output_bytes: 0,
                detail: Some("PTY EOF observed; shell exit is not yet known.".into()),
            },
        }
    }

    #[test]
    fn terminal_active_and_unknown_exit_phases_show_nothing() {
        for phase in [
            TerminalPhase::Starting,
            TerminalPhase::Running,
            TerminalPhase::Closing,
            TerminalPhase::Eof,
        ] {
            assert_eq!(terminal_view(snapshot(phase, None)).detail, None);
        }
    }

    #[test]
    fn terminal_exited_shows_the_known_exit_code() {
        assert_eq!(
            terminal_view(snapshot(TerminalPhase::Exited, Some(2)))
                .detail
                .as_deref(),
            Some("Exited · exit 2")
        );
    }

    #[test]
    fn terminal_ended_phases_show_labels_not_backend_details() {
        for (phase, label) in [
            (TerminalPhase::Exited, "Exited"),
            (TerminalPhase::Closed, "Stopped"),
            (TerminalPhase::Failed, "Failed"),
            (TerminalPhase::OutputLimit, "Output limit reached"),
            (TerminalPhase::TimedOut, "Session deadline reached"),
            (TerminalPhase::Revoked, "Authority revoked"),
        ] {
            assert_eq!(
                terminal_view(snapshot(phase, None)).detail.as_deref(),
                Some(label)
            );
        }
    }
}
