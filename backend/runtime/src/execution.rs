//! Owns tool cancellation rules and Linux command, Git, terminal and browser execution.
//! `settle_tool` either waits for an operation to finish or cancels a read-only
//! operation, returning `ToolCompletion`.
//! It does not plan agent work; `runs` chooses and coordinates the operations.

use kanto_contracts::tools::ToolCancellation;
use std::future::Future;

#[cfg(any(unix, windows))]
pub(crate) mod browser;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod command;
pub(crate) mod command_platform;
#[cfg(unix)]
pub(crate) mod engine;
#[cfg(windows)]
#[path = "execution/engine/windows.rs"]
pub(crate) mod engine;
#[cfg(unix)]
pub mod git;
#[cfg(any(unix, windows))]
pub(crate) mod json_process;
#[cfg(target_os = "linux")]
pub mod terminal;

#[derive(Debug, PartialEq, Eq)]
pub enum ToolCompletion<T> {
    Settled(T),
    Cancelled,
}

pub async fn settle_tool<T>(
    policy: ToolCancellation,
    operation: impl Future<Output = T>,
    cancellation: impl Future<Output = anyhow::Result<()>>,
) -> anyhow::Result<ToolCompletion<T>> {
    if policy == ToolCancellation::Settle {
        return Ok(ToolCompletion::Settled(operation.await));
    }
    tokio::select! {
        // Preserve an actual result when completion and cancellation arrive together.
        biased;
        result = operation => Ok(ToolCompletion::Settled(result)),
        cancelled = cancellation => { cancelled?; Ok(ToolCompletion::Cancelled) },
    }
}

/// Settle the background command jobs a run and its descendants own. A system
/// without the command supervisor never starts any.
pub(crate) async fn settle_command_jobs(
    database: &crate::storage::db::Database,
    handles: &crate::resources::RuntimeHandles,
    run: &str,
    stop: bool,
) -> anyhow::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    return command::jobs::settle_subtree(database, handles, run, stop).await;
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (database, handles, run, stop);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    struct DropMarker(Arc<AtomicBool>);
    impl Drop for DropMarker {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn cancellation_drops_a_read_only_future() {
        let dropped = Arc::new(AtomicBool::new(false));
        let marker = DropMarker(dropped.clone());
        let result = settle_tool(
            ToolCancellation::DropReadOnly,
            async move {
                let _marker = marker;
                std::future::pending::<()>().await;
            },
            async { Ok(()) },
        )
        .await
        .unwrap();
        assert_eq!(result, ToolCompletion::Cancelled);
        assert!(dropped.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn cancellation_cannot_hide_a_settling_mutation() {
        let (started, acknowledged) = tokio::sync::oneshot::channel();
        let (finish, ready) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(settle_tool(
            ToolCancellation::Settle,
            async move {
                started.send(()).unwrap();
                ready.await.unwrap()
            },
            async { Ok(()) },
        ));
        acknowledged.await.unwrap();
        assert!(!task.is_finished());
        finish.send("committed").unwrap();
        assert_eq!(
            task.await.unwrap().unwrap(),
            ToolCompletion::Settled("committed")
        );
    }

    #[tokio::test]
    async fn cancelled_plan_waits_for_sqlite_write_and_returns_the_saved_outcome() {
        use crate::storage::db::queries::todos;
        let fixture = crate::runs::admission::original_authority::tests::fixture().await;
        let accepted = fixture.queue("cancelled-plan").await;
        let database = &fixture.resources.store.database;
        let run = &accepted.run_id;
        let chat = accepted.chat_id;
        assert!(crate::runs::lifecycle::mark_running(database, run)
            .await
            .unwrap());
        let call = kanto_contracts::providers::wire::ToolCall {
            id: "plan".into(),
            name: "propose_plan".into(),
            arguments: serde_json::json!({"objective":"Fix it", "steps":[{"action":"Test it"}]}),
        };
        let plan = kanto_contracts::todos::from_plan(&call.arguments).unwrap();
        let (_, request, _, _, _) = crate::runs::service::load_execution(database, run)
            .await
            .unwrap()
            .unwrap();
        let mut writer = database.sqlite_pool().unwrap().begin().await.unwrap();
        // Hold a real SQLite write lock, not just the application's writer mutex.
        sqlx::query("update chats set title='locked' where id=$1")
            .bind(chat)
            .execute(&mut *writer)
            .await
            .unwrap();
        {
            let policy = crate::policy::cancellation_policy(&call).await;
            let task = settle_tool(
                policy,
                crate::todos::save_plan(
                    database,
                    &fixture.resources.handles.lifecycle,
                    &request,
                    run,
                    &plan,
                ),
                async { Ok(()) },
            );
            tokio::pin!(task);
            assert!(
                futures_util::poll!(task.as_mut()).is_pending(),
                "A cancelled plan must settle its write"
            );
            writer.commit().await.unwrap();
            assert!(matches!(
                task.await.unwrap(),
                ToolCompletion::Settled(Ok(true))
            ));
        }
        assert_eq!(todos::load_todos(database, chat).await.unwrap(), plan);
        fixture.close().await;
    }

    #[tokio::test]
    async fn completed_results_win_over_simultaneous_cancellation() {
        assert_eq!(
            settle_tool(ToolCancellation::DropReadOnly, async { 42 }, async {
                Ok(())
            })
            .await
            .unwrap(),
            ToolCompletion::Settled(42)
        );
    }
}
