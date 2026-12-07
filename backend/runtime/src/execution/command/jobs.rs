//! Chat-owned command tasks. Execution and tree cleanup stay in the command runner.
mod output;
use super::CommandResult;
use crate::resources::{OwnedWork, RuntimeHandles};
use crate::storage::db::{queries::background_jobs as queries, Database};
use anyhow::{ensure, Context, Result};
use kanto_contracts::tools::project::{BackgroundJob, CommandStatus, JobOutput, RunCommand};
use output::LogDirectory;
pub(crate) use output::Output;
use std::{
    collections::HashMap,
    fs::File,
    future::Future,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::{
    sync::{oneshot, watch},
    time::Instant,
};

const STOP_WAIT: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct Jobs {
    data_dir: Option<std::path::PathBuf>,
    running: Mutex<HashMap<String, Arc<ActiveJob>>>,
    reads: tokio::sync::Mutex<()>,
}
impl Jobs {
    pub(crate) fn new(data_dir: &Path) -> Self {
        Self {
            data_dir: Some(data_dir.to_owned()),
            ..Self::default()
        }
    }
    pub(crate) fn data_dir(&self) -> Result<std::path::PathBuf> {
        self.data_dir.clone().ok_or_else(|| {
            anyhow::anyhow!("Background commands require the runtime's data directory.")
        })
    }
}
pub(super) struct ActiveJob {
    pub(super) output: Arc<Output>,
    stop: watch::Sender<bool>,
    finished: watch::Sender<bool>,
    process_settled: AtomicBool,
}
impl ActiveJob {
    pub(super) fn confirm_process_settled(&self) {
        self.process_settled.store(true, Ordering::Release);
    }

    async fn wait_until_finished(&self, stop_deadline: Option<Instant>) -> Result<()> {
        let mut finished = self.finished.subscribe();
        let wait = finished.wait_for(|finished| *finished);
        if let Some(deadline) = stop_deadline {
            match tokio::time::timeout_at(deadline, wait).await {
                Ok(result) => {
                    result?;
                }
                Err(_) if self.process_settled.load(Ordering::Acquire) => {
                    anyhow::bail!("The command stopped, but its result could not yet be saved.");
                }
                Err(_) => {
                    anyhow::bail!(
                        "Command cleanup is not yet confirmed. Check again before retrying."
                    );
                }
            }
        } else {
            wait.await?;
        }
        Ok(())
    }
}

tokio::task_local! { static ACTIVE_JOB: Arc<ActiveJob>; }
pub(super) fn current_job() -> Option<Arc<ActiveJob>> {
    ACTIVE_JOB.try_with(Arc::clone).ok()
}

pub(crate) async fn start<F, Fut>(
    database: &Database,
    handles: &RuntimeHandles,
    chat: i64,
    run: &str,
    principal: &str,
    command: &RunCommand,
    execute: F,
) -> Result<String>
where
    F: FnOnce(watch::Receiver<bool>) -> Fut + Send + 'static,
    Fut: Future<Output = Result<CommandResult>> + Send + 'static,
{
    let (database, handles) = (database.clone(), handles.clone());
    let job = BackgroundJob {
        id: format!("job-{:032x}", rand::random::<u128>()),
        chat_id: chat,
        started_by_run_id: run.into(),
        command: command.command.clone(),
        cwd: command.cwd.clone(),
        notify: command.notify.unwrap_or_default(),
        status: "running".into(),
        exit_code: None,
        started_at: i64::try_from(crate::storage::unix_timestamp()?)?,
        ended_at: None,
    };
    let principal = principal.to_owned();
    let lifecycle = handles.lifecycle.clone();
    let clocks = crate::codemode::script_deadlines();
    let (started, reply) = oneshot::channel();
    lifecycle
        .spawn(
            OwnedWork::Effect,
            None,
            start_owned(database, handles, job, principal, clocks, execute, started),
        )
        .context("Runtime stopped; no new command started.")?;
    reply
        .await
        .context("Background command owner stopped before confirming admission.")?
}

async fn insert_job(
    database: Database,
    handles: RuntimeHandles,
    job: BackgroundJob,
    principal: String,
    clocks: &[crate::codemode::Deadline],
) -> Result<Arc<ActiveJob>> {
    ensure!(
        !handles.lifecycle.is_stopping(),
        "Runtime stopped; no new command started."
    );
    let id = job.id.clone();
    let directory = LogDirectory::create(&handles.jobs.data_dir()?)?;
    let output = Output::create(database.clone(), job.clone(), directory)?;
    let active = Arc::new(ActiveJob {
        output,
        stop: watch::channel(false).0,
        finished: watch::channel(false).0,
        process_settled: Default::default(),
    });
    match handles.jobs.running.lock() {
        Ok(mut running) => {
            running.insert(id.clone(), active.clone());
        }
        Err(_) => {
            let _ = active.output.directory.remove(&id);
            anyhow::bail!("Command registry unavailable");
        }
    }
    let admission = async {
        let mut tx = database.write_transaction().await?;
        queries::insert_in(&mut tx, &job, &principal).await?;
        ensure!(
            !clocks.iter().any(|clock| clock.expired()),
            "Script stopped; no new background command started."
        );
        tx.commit().await
    }
    .await;
    if let Err(error) = admission {
        if let Ok(mut running) = handles.jobs.running.lock() {
            running.remove(&id);
        }
        let _ = active.output.directory.remove(&id);
        return Err(error);
    }
    Ok(active)
}

async fn start_owned<F, Fut>(
    database: Database,
    handles: RuntimeHandles,
    job: BackgroundJob,
    principal: String,
    clocks: Vec<crate::codemode::Deadline>,
    execute: F,
    started: oneshot::Sender<Result<String>>,
) where
    F: FnOnce(watch::Receiver<bool>) -> Fut + Send + 'static,
    Fut: Future<Output = Result<CommandResult>> + Send + 'static,
{
    // A caller abort drops only the reply receiver. Give log creation and
    // insertion to a blocking effect so forced teardown cannot split them.
    let inserted = async {
        let executor = tokio::runtime::Handle::current();
        let (database, handles, job) = (database.clone(), handles.clone(), job.clone());
        let lifecycle = handles.lifecycle.clone();
        let clocks = clocks.clone();
        lifecycle
            .spawn_blocking_effect(None, move || {
                executor.block_on(insert_job(database, handles, job, principal, &clocks))
            })
            .context("Runtime stopped; no new command started.")?
            .await?
    }
    .await;
    let active = match inserted {
        Ok(active) => active,
        Err(error) => {
            let _ = started.send(Err(error));
            return;
        }
    };
    if handles.lifecycle.is_stopping() || clocks.iter().any(|clock| clock.expired()) {
        // No command was launched. Retry publication on this async owner, not
        // the blocking worker. Final teardown can leave the row for recovery.
        active.confirm_process_settled();
        drop(execute);
        let _ = started.send(Err(anyhow::anyhow!(
            "Runtime or script stopped; no new command started."
        )));
        finish_job(
            &database,
            &handles.jobs,
            &active,
            &job,
            "interrupted",
            None,
            "Background command interrupted before spawn.",
        )
        .await;
        return;
    }
    let _ = started.send(Ok(job.id.clone()));
    let output = &active.output;
    let command = ACTIVE_JOB.scope(active.clone(), execute(active.stop.subscribe()));
    tokio::pin!(command);
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.tick().await;
    let result = loop {
        tokio::select! {
            result = &mut command => break result,
            _ = tick.tick() => {
                // Deleting the chat removes the job row; stop its process tree then.
                if !queries::exists(&database, job.chat_id, &job.id).await.unwrap_or(true) {
                    active.stop.send_replace(true);
                }
                if let Err(error) = output.report_lines(false).await {
                    tracing::warn!(%error, "Command output report failed");
                }
            }
        }
    };
    if result
        .as_ref()
        .is_ok_and(|report| report.outcome.cleanup_confirmed)
    {
        active.confirm_process_settled();
    }
    let (status, code) = match &result {
        Ok(report) => (
            match report.outcome.status {
                CommandStatus::Exited => "exited",
                CommandStatus::TimedOut => "timed_out",
                CommandStatus::Cancelled => "stopped",
                _ => "interrupted",
            },
            report
                .outcome
                .exit_code
                .or_else(|| report.outcome.signal.map(|signal| 128 + signal)),
        ),
        Err(_) => ("interrupted", None),
    };
    if let Err(error) = &result {
        let message = format!("\nCommand failed: {error:#}\n");
        let previews = message
            .lines()
            .map(|line| line.chars().take(1024).collect())
            .collect();
        let _ = output.append(message.as_bytes(), previews).await;
    }
    let tail = output
        .tail()
        .await
        .unwrap_or_else(|error| format!("Output unavailable: {error}"));
    let report = end_report(&job, status, code, &tail);
    finish_job(
        &database,
        &handles.jobs,
        &active,
        &job,
        status,
        code,
        &report,
    )
    .await;
}

async fn finish_job(
    database: &Database,
    jobs: &Jobs,
    active: &ActiveJob,
    job: &BackgroundJob,
    status: &str,
    code: Option<i32>,
    report: &str,
) {
    let id = &job.id;
    let output = &active.output;
    let mut delay = Duration::from_millis(100);
    loop {
        if matches!(queries::exists(database, job.chat_id, id).await, Ok(false)) {
            break;
        }
        let saved = async {
            output.report_lines(true).await?;
            queries::finish(database, id, status, code, report).await
        }
        .await;
        match saved {
            Ok(()) => break,
            Err(error) => {
                tracing::warn!(job = %id, %error, "Could not save background command exit; retrying")
            }
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(Duration::from_secs(5));
    }
    if matches!(queries::exists(database, job.chat_id, id).await, Ok(false)) {
        let _ = output.directory.remove(id);
    }
    active.finished.send_replace(true);
    output.changed.notify_waiters();
    if let Ok(mut running) = jobs.running.lock() {
        running.remove(id);
    }
}

fn end_report(job: &BackgroundJob, status: &str, code: Option<i32>, output: &str) -> String {
    let command: String = job.command.chars().take(120).collect();
    let code = code
        .map(|code| code.to_string())
        .unwrap_or_else(|| "unknown".into());
    format!(
        "Background command {} (`{command}`) exited with {code} ({status})\n{output}",
        job.id
    )
}

fn startup_log_directory(data_dir: &Path) -> Option<LogDirectory> {
    match LogDirectory::open(data_dir) {
        Ok(directory) => Some(directory),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            tracing::warn!(%error, "Skipping unavailable background command logs at startup");
            None
        }
    }
}

/// Called once before startup admits work. Processes are never silently restarted.
pub async fn recover(database: &Database, data_dir: &Path) -> Result<()> {
    let directory = startup_log_directory(data_dir);
    for job in queries::running(database).await? {
        let tail = match &directory {
            Some(directory) => output::tail_file(directory, &job.id)
                .await
                .unwrap_or_default(),
            None => String::new(),
        };
        queries::finish(
            database,
            &job.id,
            "interrupted",
            None,
            &end_report(&job, "interrupted", None, &tail),
        )
        .await?;
    }
    Ok(())
}

/// Startup only: remove logs whose chat/job rows were deleted before cleanup completed.
pub async fn remove_orphan_logs(database: &Database, data_dir: &Path) -> Result<()> {
    let Some(directory) = startup_log_directory(data_dir) else {
        return Ok(());
    };
    let retained = queries::retained_ids(database).await?.into_iter().collect();
    directory.remove_orphans(&retained)
}

pub(crate) fn remove_logs(data_dir: &Path, ids: &[String]) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let directory = match LogDirectory::open(data_dir) {
        Ok(directory) => directory,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    for id in ids {
        if let Err(error) = directory.remove(id) {
            tracing::warn!(%error, "Could not remove deleted chat's command log");
        }
    }
    Ok(())
}

pub async fn list(
    database: &Database,
    principal: &crate::identity::Principal,
    chat: i64,
    before: Option<&str>,
) -> Result<Vec<BackgroundJob>> {
    authorize(database, principal, chat).await?;
    queries::list(database, chat, principal.user_id(), before).await
}

#[derive(Debug)]
pub struct JobForbidden;

impl std::fmt::Display for JobForbidden {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("You can't control this background command.")
    }
}

impl std::error::Error for JobForbidden {}

pub async fn authorize(
    database: &Database,
    principal: &crate::identity::Principal,
    chat: i64,
) -> Result<()> {
    ensure!(principal.is_admin(), JobForbidden);
    let mut tx = database.transaction().await?;
    ensure!(crate::storage::db::queries::conversations::runtime_selections::access_preference_authorized(&mut tx, chat, principal.user_id()).await?,
        JobForbidden);
    tx.rollback().await?;
    Ok(())
}

/// Chat authority plus ownership of one command: only the principal that
/// started it can read or stop it.
pub async fn authorize_job(
    database: &Database,
    principal: &crate::identity::Principal,
    chat: i64,
    id: &str,
) -> Result<()> {
    authorize(database, principal, chat).await?;
    ensure!(
        queries::owned(database, chat, principal.user_id(), id).await?,
        JobForbidden
    );
    Ok(())
}

pub async fn stop(
    resources: &crate::resources::RuntimeResources,
    caller: &crate::identity::caller::AuthenticatedCaller,
    chat: i64,
    id: &str,
) -> Result<JobOutput> {
    use crate::identity::caller::CallerRefusal;
    ensure!(caller.runtime_matches(resources), JobForbidden);
    let database = &resources.store.database;
    let principal = caller.principal();
    let verify = async {
        caller.verify().await.map_err(|error| {
            if CallerRefusal::is_invalid(&error) {
                JobForbidden.into()
            } else {
                error
            }
        })
    };
    let result = stop_in_chat(database, &resources.handles, principal, chat, id, verify).await?;
    authorize_job(database, principal, chat, id).await?;
    Ok(result)
}

pub(crate) async fn stop_in_chat(
    database: &Database,
    handles: &RuntimeHandles,
    principal: &crate::identity::Principal,
    chat: i64,
    id: &str,
    verify: impl std::future::Future<Output = Result<()>>,
) -> Result<JobOutput> {
    authorize_job(database, principal, chat, id).await?;
    let active = handles
        .jobs
        .running
        .lock()
        .map_err(|_| anyhow::anyhow!("Command registry unavailable"))?
        .get(id)
        .cloned();
    verify.await?;
    if let Some(active) = active {
        active.stop.send_replace(true);
        active
            .wait_until_finished(Some(Instant::now() + STOP_WAIT))
            .await?;
    } else {
        let stored = queries::get(database, chat, id).await?;
        ensure!(
            stored.job.status != "running",
            "Background command owner is unavailable; restart recovery must interrupt this job."
        );
    }
    read(database, handles, chat, id, 0, None).await
}
/// Workflow settlement uses the actual command owner, including commands whose
/// starting worker already completed. A missing live owner cannot be declared
/// stopped from its row alone; startup recovery remains the owner of that case.
pub(crate) async fn settle_subtree(
    database: &Database,
    handles: &RuntimeHandles,
    run: &str,
    stop: bool,
) -> Result<()> {
    let jobs = queries::subtree_jobs(database, run).await?;
    // Signal every owned command before awaiting any one of them.
    let deadline = stop.then(|| Instant::now() + STOP_WAIT);
    let mut waiting = Vec::new();
    for (id, chat) in jobs {
        let active = handles
            .jobs
            .running
            .lock()
            .map_err(|_| anyhow::anyhow!("Command registry unavailable"))?
            .get(&id)
            .cloned();
        if stop {
            if let Some(active) = &active {
                active.stop.send_replace(true);
            }
        }
        waiting.push((id, chat, active));
    }
    for (id, chat, active) in waiting {
        if let Some(active) = active {
            active.wait_until_finished(deadline).await?;
        }
        let stored = queries::get(database, chat, &id).await?;
        ensure!(
            stored.job.status != "running",
            "Background command {id} settlement is unconfirmed; its actual owner or restart recovery must settle it."
        );
    }
    Ok(())
}
/// Read a bounded output chunk without consuming or controlling the job.
pub async fn read_owned(
    resources: &crate::resources::RuntimeResources,
    principal: &crate::identity::Principal,
    chat: i64,
    id: &str,
    offset: Option<i64>,
) -> Result<JobOutput> {
    let database = &resources.store.database;
    authorize_job(database, principal, chat, id).await?;
    let output = read(database, &resources.handles, chat, id, 1, offset).await?;
    authorize_job(database, principal, chat, id).await?;
    Ok(output)
}

pub(crate) async fn read(
    database: &Database,
    handles: &RuntimeHandles,
    chat: i64,
    id: &str,
    wait: u64,
    offset: Option<i64>,
) -> Result<JobOutput> {
    ensure!(wait <= 600, "wait_seconds must be between 0 and 600.");
    ensure!(
        offset.is_none_or(|offset| offset >= 0),
        "offset must be nonnegative."
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(wait);
    loop {
        let active = handles
            .jobs
            .running
            .lock()
            .map_err(|_| anyhow::anyhow!("Command registry unavailable"))?
            .get(id)
            .cloned();
        let mut changed = active
            .as_ref()
            .map(|active| Box::pin(active.output.changed.notified()));
        if let Some(changed) = &mut changed {
            changed.as_mut().enable();
        }
        let _reader = handles.jobs.reads.lock().await;
        let _writer = match &active {
            Some(active) => Some(active.output.lock.lock().await),
            None => None,
        };
        let stored = queries::get(database, chat, id).await?;
        let directory;
        let logs = if let Some(active) = &active {
            &active.output.directory
        } else {
            directory = LogDirectory::open(&handles.jobs.data_dir()?)?;
            &directory
        };
        let (bytes, end) = output::read_file(logs, &stored, offset).await?;
        if !bytes.is_empty()
            || stored.job.status != "running"
            || tokio::time::Instant::now() >= deadline
        {
            return Ok(JobOutput {
                next_offset: end,
                job_id: id.into(),
                status: stored.job.status,
                exit_code: stored.job.exit_code,
                output: String::from_utf8_lossy(&bytes).into_owned(),
            });
        }
        drop(_writer);
        drop(_reader);
        if let Some(changed) = changed {
            let _ = tokio::time::timeout_at(deadline, changed).await;
        } else {
            tokio::time::sleep_until(deadline).await;
        }
    }
}

#[cfg(test)]
mod tests;
