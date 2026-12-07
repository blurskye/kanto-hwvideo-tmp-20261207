//! The run list across chats for a time window: the dashboard's timeline and Done feed.

use crate::api::{
    ProjectName, RunHistoryKind, RunHistoryOrigin, RunHistoryPage, RunHistoryRow, RunHistoryState,
};
use crate::machines::{self, describe};
use kanto_client::{
    conversations::ConversationConnection, projects::ProjectConnection, runs::RunHistoryConnection,
};
use kanto_contracts::projects::ProjectDirectory;
use kanto_contracts::runs::{
    history::{RunKind, RunListRequest, RunOrigin, RunRecord},
    RunLifecycleState,
};

pub(crate) async fn list(
    machine_id: String,
    from: i64,
    to: i64,
    before: Option<i64>,
    limit: u16,
) -> Result<RunHistoryPage, String> {
    let page = machines::connection(&machine_id)?
        .list_runs(RunListRequest {
            from,
            to,
            before,
            limit,
            active_only: false,
        })
        .await
        .map_err(describe)?;
    Ok(RunHistoryPage {
        runs: page.runs.into_iter().map(row).collect(),
        next_before: page.next_before,
    })
}

/// Project names under every id a row may carry: saved projects by their id, and
/// registered directories by theirs and by their saved project's.
pub(crate) async fn project_names(machine_id: String) -> Result<Vec<ProjectName>, String> {
    let connection = machines::connection(&machine_id)?;
    let saved = connection.list_projects().await.map_err(describe)?;
    let directories = connection.projects().await.map_err(describe)?;
    Ok(names(
        saved
            .into_iter()
            .map(|project| (project.id, project.title))
            .collect(),
        directories,
    ))
}

fn names(saved: Vec<(i64, String)>, directories: Vec<ProjectDirectory>) -> Vec<ProjectName> {
    let mut names: Vec<ProjectName> = saved
        .iter()
        .map(|(id, title)| ProjectName {
            id: id.to_string(),
            name: title.clone(),
        })
        .collect();
    for directory in directories {
        if let Some(record) = directory.record_id {
            if !saved.iter().any(|(id, _)| *id == record) {
                names.push(ProjectName {
                    id: record.to_string(),
                    name: directory.label.clone(),
                });
            }
        }
        names.push(ProjectName {
            id: directory.id,
            name: directory.label,
        });
    }
    names
}

fn row(run: RunRecord) -> RunHistoryRow {
    RunHistoryRow {
        run_id: run.run_id,
        chat_id: run.chat_id,
        parent_run_id: run.parent_run_id,
        kind: match run.kind {
            RunKind::Chat => RunHistoryKind::Chat,
            RunKind::Subagent => RunHistoryKind::Subagent,
            RunKind::Bot => RunHistoryKind::Bot,
            RunKind::Workflow => RunHistoryKind::Workflow,
        },
        title: run.title,
        agent_id: run.agent_id,
        model: run.model,
        project_id: run.project_id,
        bot_id: run.bot_id,
        origin: match run.origin {
            RunOrigin::Session => RunHistoryOrigin::Session,
            RunOrigin::Schedule { occurrence_id } => RunHistoryOrigin::Schedule { occurrence_id },
            RunOrigin::Connector { connection_id } => RunHistoryOrigin::Connector { connection_id },
        },
        created_at: run.created_at,
        settled_at: run.settled_at,
        state: match run.status {
            RunLifecycleState::Queued => RunHistoryState::Queued,
            RunLifecycleState::Running => RunHistoryState::Running,
            RunLifecycleState::Cancelling => RunHistoryState::Cancelling,
            RunLifecycleState::Completed => RunHistoryState::Completed,
            RunLifecycleState::Failed => RunHistoryState::Failed,
            RunLifecycleState::Cancelled => RunHistoryState::Cancelled,
            RunLifecycleState::Interrupted => RunHistoryState::Interrupted,
        },
        worker_count: run.worker_count,
        step: run.step,
        report: run.report,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_keep_every_field_and_name_each_origin() {
        let record = |origin| RunRecord {
            run_id: "r".into(),
            chat_id: 4,
            parent_run_id: Some("p".into()),
            kind: RunKind::Bot,
            title: "t".into(),
            agent_id: Some("a".into()),
            agent_name: None,
            assignment: None,
            model: Some("m".into()),
            project_id: Some("9".into()),
            bot_id: Some("b".into()),
            origin,
            created_at: 10,
            settled_at: Some(20),
            status: RunLifecycleState::Cancelled,
            worker_count: 2,
            step: Some("s".into()),
            report: Some("x".into()),
        };
        let converted = row(record(RunOrigin::Connector {
            connection_id: "c".into(),
        }));
        assert_eq!(converted.kind, RunHistoryKind::Bot);
        assert_eq!(converted.state, RunHistoryState::Cancelled);
        assert_eq!(
            converted.origin,
            RunHistoryOrigin::Connector {
                connection_id: "c".into()
            }
        );
        assert_eq!(
            (
                converted.created_at,
                converted.settled_at,
                converted.worker_count
            ),
            (10, Some(20), 2)
        );
        assert_eq!(converted.project_id.as_deref(), Some("9"));
        assert_eq!(
            row(record(RunOrigin::Session)).origin,
            RunHistoryOrigin::Session
        );
    }

    #[test]
    fn project_names_cover_saved_ids_and_directory_ids() {
        let directory = |id: &str, label: &str, record| ProjectDirectory {
            id: id.into(),
            label: label.into(),
            path: "/p".into(),
            record_id: record,
        };
        let named = names(
            vec![(9, "Kanto".into())],
            vec![
                directory("dir-1", "kanto", Some(9)),
                directory("dir-2", "Research lab", Some(4)),
                directory("dir-3", "Loose", None),
            ],
        );
        let pairs: Vec<_> = named
            .iter()
            .map(|name| (name.id.as_str(), name.name.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("9", "Kanto"),
                ("dir-1", "kanto"),
                ("4", "Research lab"),
                ("dir-2", "Research lab"),
                ("dir-3", "Loose"),
            ]
        );
    }
}
