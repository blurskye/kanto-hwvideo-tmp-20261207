//! Background commands exercised by model tool calls, not a substitute runner.
use super::*;
use crate::execution::command::jobs;
use crate::storage::db::queries::background_jobs as queries;

static JOB_TESTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone)]
pub(super) enum Scenario {
    Command(Value),
    /// A background worker starts the command, then answers and ends.
    WorkerCommand(Value),
    OutputAndStop,
    Limit,
}

pub(super) async fn answer(script: &Script, input: &Value, scenario: Scenario) -> String {
    let messages = input["messages"].as_array().unwrap();
    let result = |id: &str| {
        messages
            .iter()
            .find(|m| m["role"] == "tool" && m["tool_call_id"] == id)
            .and_then(|m| m["content"].as_str())
    };
    match scenario {
        Scenario::Command(command) => {
            if messages.iter().any(|m| {
                m["content"]
                    .as_str()
                    .is_some_and(|s| s.contains("Background command report"))
            }) {
                return text("ROOT-SAW-JOB-REPORT");
            }
            if result("start-job").is_some() {
                if script.busy && result("job-boundary").is_none() {
                    open(&script.root_gate).await;
                    return call("job-boundary", "list_projects", json!({}));
                }
                return text("ROOT-JOB-STARTED");
            }
            call("start-job", "command_run", command)
        }
        Scenario::WorkerCommand(command) => {
            let is_worker = messages
                .iter()
                .any(|m| m["role"] == "user" && m["content"].as_str() == Some(CHILD_TASK));
            if is_worker {
                if result("worker-start").is_some() {
                    return text("WORKER-FINISHED");
                }
                return call("worker-start", "command_run", command);
            }
            if messages.iter().any(|m| {
                m["content"]
                    .as_str()
                    .is_some_and(|s| s.contains("Background command report"))
            }) {
                return text("ROOT-SAW-JOB-REPORT");
            }
            if result("root-delegate").is_some() {
                return text("ROOT-WAITS");
            }
            call(
                "root-delegate",
                "subagent_start",
                json!({"agent_id":"worker","task":CHILD_TASK,"background":true}),
            )
        }
        Scenario::OutputAndStop => {
            let Some(started) = result("start-job") else {
                return call(
                    "start-job",
                    "command_run",
                    json!({"background":true,"command":"sleep 30 & echo $! > child.pid; sleep 0.4; echo first; sleep 1; echo second; wait","timeout_seconds":30}),
                );
            };
            let id: Value = serde_json::from_str(started).expect("background start returns JSON");
            if result("read-first").is_none() {
                return call(
                    "read-first",
                    "command_output",
                    json!({"job_id":id["job_id"],"wait_seconds":3}),
                );
            }
            if result("read-second").is_none() {
                return call(
                    "read-second",
                    "command_output",
                    json!({"job_id":id["job_id"],"wait_seconds":3}),
                );
            }
            if result("stop-job").is_none() {
                return call("stop-job", "command_stop", json!({"job_id":id["job_id"]}));
            }
            if result("read-final").is_none() {
                return call(
                    "read-final",
                    "command_output",
                    json!({"job_id":id["job_id"]}),
                );
            }
            text("OUTPUT-AND-STOP-DONE")
        }
        Scenario::Limit => {
            for n in 0..9 {
                let id = format!("start-{n}");
                if result(&id).is_none() {
                    return call(
                        &id,
                        "command_run",
                        json!({"background":true,"command":"sleep 30","timeout_seconds":30}),
                    );
                }
            }
            text("LIMIT-DONE")
        }
    }
}

impl Harness {
    async fn start_jobs(busy: bool, scenario: Scenario) -> Self {
        let (harness, directory) = Self::prepare_jobs(busy, scenario).await;
        harness.launch_jobs(directory).await;
        harness
    }
    /// The harness and its selected project, with the root not yet queued.
    pub(super) async fn prepare_jobs(busy: bool, scenario: Scenario) -> (Self, String) {
        let harness = Harness::start(busy, 1, false).await;
        accepted_fixture::consent(&harness.resources, &harness.caller, 30, 40, 120).await;
        *harness.script.job_script.lock().unwrap() = Some(scenario);
        let path = harness.fixture.root.join("commands");
        std::fs::create_dir(&path).unwrap();
        // Select the project the way the product does, so a delegated worker can
        // inherit the root's project grant.
        let selection = crate::projects::selection::select(
            harness.database(),
            harness.caller.principal(),
            kanto_contracts::projects::ProjectTarget::Directory(path.to_str().unwrap().into()),
            None,
        )
        .await
        .unwrap();
        let directory = selection.directory.unwrap().id;
        (harness, directory)
    }
    pub(super) async fn launch_jobs(&self, directory: String) {
        let harness = self;
        accepted_fixture::queue(
            &harness.resources,
            &harness.caller,
            AgentChatIntent {
                codemode: None,
                chat_id: 1,
                prompt: ROOT_TASK.into(),
                mode: AgentRunMode::Build,
                access_scope: AccessScope::FullAccess,
                preferred_provider_id: Some("custom".into()),
                preferred_account_id: Some(ACCOUNT.into()),
                preferred_model_id: Some(MODEL.into()),
                project_directory_id: Some(directory),
                agent_id: Some("lead".into()),
                bot_id: None,
                thinking_variant: None,
                speed_variant: None,
                attachment_ids: vec![],
                model_selection: None,
                worktree: None,
            },
            ROOT,
        )
        .await;
        ensure_run_started(
            &accepted_fixture::context(&harness.resources, &harness.caller),
            ROOT,
        )
        .await
        .unwrap();
    }
    pub(super) async fn job(&self) -> kanto_contracts::tools::project::BackgroundJob {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(job) = queries::list(self.database(), 1, "owner", None)
                .await
                .unwrap()
                .into_iter()
                .next()
            {
                return job;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "{}",
                self.explain().await
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    pub(super) async fn job_ended(
        &self,
        id: &str,
    ) -> kanto_contracts::tools::project::BackgroundJob {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        loop {
            let job = queries::get(self.database(), 1, id).await.unwrap().job;
            if job.status != "running" {
                return job;
            }
            assert!(tokio::time::Instant::now() < deadline, "job still running");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    fn tool_result(&self, id: &str) -> String {
        self.script
            .requests
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find_map(|input| {
                input["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|m| m["tool_call_id"] == id)
                    .and_then(|m| m["content"].as_str())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| panic!("No tool result for {id}"))
    }
}

/// Required when explicitly running these real-command integration tests.
async fn require_user_systemd() {
    let systemctl =
        crate::execution::command::system_tool("systemctl").expect("systemctl is required");
    crate::execution::command::require_supervisor(&systemctl)
        .await
        .expect("a usable user-systemd session is required");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires real background commands and a usable user-systemd session"]
async fn background_jobs_return_immediately_and_report_to_busy_and_idle_roots() {
    require_user_systemd().await;
    let _serial = JOB_TESTS.lock().await;
    for busy in [false, true] {
        let harness = Harness::start_jobs(busy, Scenario::Command(json!({"command":"while [ ! -f release ]; do sleep 0.1; done; echo job-finished; exit 7","background":true}))).await;
        let job = harness.job().await;
        if !busy {
            original_fixture::terminal(harness.database(), ROOT).await;
        } else {
            until!(
                harness,
                "background tool result",
                harness.script.requests_containing("job_id") > 0
            );
        }
        assert_eq!(
            queries::get(harness.database(), 1, &job.id)
                .await
                .unwrap()
                .job
                .status,
            "running"
        );
        std::fs::write(harness.fixture.root.join("commands/release"), "go").unwrap();
        let ended = harness.job_ended(&job.id).await;
        let output = jobs::read(
            harness.database(),
            &harness.resources.handles,
            1,
            &job.id,
            0,
            None,
        )
        .await
        .unwrap();
        assert_eq!(ended.status, "exited", "{}", output.output);
        assert_eq!(ended.exit_code, Some(7));
        if busy {
            harness.script.root_gate.send_replace(true);
        } else {
            harness.dispatch_twice().await;
        }
        until!(
            harness,
            "job report at provider",
            harness
                .script
                .requests_containing("Background command report")
                > 0
        );
        original_fixture::terminal(harness.database(), ROOT).await;
        assert_eq!(harness.count("select count(*) from root_reports where job_id is not null and consumed_message_id is not null").await, 1);
        if !busy {
            assert_eq!(
                harness
                    .count("select count(*) from agent_runs where previous_run_id='root-run'")
                    .await,
                1
            );
        }
        harness.close().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires real background commands and a usable user-systemd session"]
async fn background_jobs_output_waits_returns_only_new_bytes_and_stop_kills_the_tree() {
    require_user_systemd().await;
    let _serial = JOB_TESTS.lock().await;
    let harness = Harness::start_jobs(false, Scenario::OutputAndStop).await;
    original_fixture::terminal(harness.database(), ROOT).await;
    let result = |id: &str| {
        let output = harness.tool_result(id);
        serde_json::from_str::<Value>(&output)
            .unwrap_or_else(|error| panic!("{id} returned {output:?}, not job JSON: {error}"))
    };
    let first = result("read-first");
    let second = result("read-second");
    let stopped = result("stop-job");
    let final_read = result("read-final");
    assert_eq!(first["output"], "first\n");
    assert_eq!(second["output"], "second\n");
    assert_eq!(stopped["status"], "stopped");
    assert!(stopped["output"]
        .as_str()
        .unwrap()
        .contains("first\nsecond\n"));
    assert_eq!(final_read["output"], "");
    assert_eq!(final_read["status"], "stopped");
    assert_eq!(final_read["job_id"], stopped["job_id"]);
    let pid = std::fs::read_to_string(harness.fixture.root.join("commands/child.pid")).unwrap();
    let stat = std::fs::read_to_string(format!("/proc/{}/stat", pid.trim()));
    assert!(
        stat.is_err() || stat.unwrap().split(") ").nth(1).unwrap().starts_with('Z'),
        "child is still alive"
    );
    harness.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires real background commands and a usable user-systemd session"]
async fn background_jobs_monitor_batches_lines_and_summarizes_floods() {
    require_user_systemd().await;
    let _serial = JOB_TESTS.lock().await;
    let harness = Harness::start_jobs(false, Scenario::Command(json!({"background":true,"notify":"lines","command":"for i in 1 2 3; do echo $i; sleep 0.2; done; sleep 1.2; i=0; while [ $i -lt 250 ]; do echo flood-$i; i=$((i+1)); done; sleep 1.2"}))).await;
    let job = harness.job().await;
    let ended = harness.job_ended(&job.id).await;
    assert_eq!(ended.status, "exited");
    let reports: Vec<String> =
        sqlx::query_scalar("select content from root_reports where job_id=$1 order by id")
            .bind(&job.id)
            .fetch_all(harness.database().sqlite_pool().unwrap())
            .await
            .unwrap();
    assert!(reports.iter().any(|s| s.contains("1\n2\n3")), "{reports:?}");
    assert_eq!(
        reports
            .iter()
            .filter(|s| s.contains("more lines; read them with command_output"))
            .count(),
        1
    );
    for report in reports.iter().filter(|s| s.contains(" output:\n")) {
        assert!(report.lines().count() <= 51);
    }
    harness.dispatch_twice().await;
    until!(
        harness,
        "line reports reach the root",
        harness
            .script
            .requests_containing("Background command report")
            > 0
    );
    harness.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires real background commands and a usable user-systemd session"]
async fn background_jobs_limit_eight_survive_run_stop_and_revocation_stops_them() {
    require_user_systemd().await;
    let _serial = JOB_TESTS.lock().await;
    let (harness, directory) = Harness::prepare_jobs(false, Scenario::Limit).await;
    test_support::seed_user(harness.database(), "other").await;
    harness.launch_jobs(directory.clone()).await;
    original_fixture::terminal(harness.database(), ROOT).await;
    assert!(harness
        .tool_result("start-8")
        .contains("8 running background commands"));
    assert_eq!(queries::running(harness.database()).await.unwrap().len(), 8);
    cancellation::request_cancellation(harness.database(), ROOT)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(queries::running(harness.database()).await.unwrap().len(), 8);
    // Revoke current ownership through the real project epoch trigger without
    // deleting the selected directory or its accepted provenance.
    crate::storage::db::queries::projects::fixture_set_workspace_owner(
        harness.database(),
        &directory,
        "other",
    )
    .await
    .unwrap();
    for job in queries::list(harness.database(), 1, "owner", None)
        .await
        .unwrap()
    {
        assert_eq!(harness.job_ended(&job.id).await.status, "stopped");
    }
    assert_eq!(harness.count("select count(*) from root_reports where job_id is not null and consumed_message_id is null").await, 8);
    harness.dispatch_twice().await;
    assert_eq!(
        harness
            .count("select count(*) from agent_runs where previous_run_id='root-run'")
            .await,
        0
    );
    harness.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn background_jobs_shutdown_and_startup_recovery_queue_interruption_without_relaunch() {
    let _serial = JOB_TESTS.lock().await;
    let harness = Harness::start_jobs(
        false,
        Scenario::Command(json!({"background":true,"command":"echo started; sleep 30"})),
    )
    .await;
    let job = harness.job().await;
    original_fixture::terminal(harness.database(), ROOT).await;
    harness
        .resources
        .shutdown_owned_work(Duration::from_secs(5))
        .await;
    assert_ne!(
        queries::get(harness.database(), 1, &job.id)
            .await
            .unwrap()
            .job
            .status,
        "running"
    );
    sqlx::query("delete from root_reports where job_id=$1")
        .bind(&job.id)
        .execute(harness.database().sqlite_pool().unwrap())
        .await
        .unwrap();
    sqlx::query("update background_jobs set status='running',ended_at=null where id=$1")
        .bind(&job.id)
        .execute(harness.database().sqlite_pool().unwrap())
        .await
        .unwrap();
    for _ in 0..2 {
        jobs::recover(harness.database(), &harness.resources.data_dir)
            .await
            .unwrap();
    }
    assert_eq!(
        queries::get(harness.database(), 1, &job.id)
            .await
            .unwrap()
            .job
            .status,
        "interrupted"
    );
    assert_eq!(
        harness
            .count("select count(*) from root_reports where job_id is not null")
            .await,
        1
    );
    harness.close().await;
}

/// The first background command row, whichever chat the worker ran it in.
async fn first_job(harness: &Harness) -> (String, i64) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(row) =
            sqlx::query_as("select id,chat_id from background_jobs order by started_at limit 1")
                .fetch_optional(harness.database().sqlite_pool().unwrap())
                .await
                .unwrap()
        {
            return row;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{}",
            harness.explain().await
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The worker the root delegated. The root's first answer creates it, so wait.
pub(super) async fn worker_run(harness: &Harness) -> String {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(id) =
            sqlx::query_scalar::<_, String>("select id from agent_runs where parent_run_id=$1")
                .bind(ROOT)
                .fetch_optional(harness.database().sqlite_pool().unwrap())
                .await
                .unwrap()
        {
            return id;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{}",
            harness.explain().await
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The worker starts a background command and ends first. The command exits
/// later; its report must reach the root in the root's own chat, not the worker's.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires real background commands and a usable user-systemd session"]
async fn a_worker_command_that_exits_after_the_worker_reports_to_the_root() {
    require_user_systemd().await;
    let _serial = JOB_TESTS.lock().await;
    let harness = Harness::start_jobs(
        false,
        Scenario::WorkerCommand(json!({"background":true,"command":"while [ ! -f release ]; do sleep 0.1; done; echo worker-job-finished; exit 0"})),
    )
    .await;
    let worker = worker_run(&harness).await;
    original_fixture::terminal(harness.database(), &worker).await;
    let (job, job_chat) = first_job(&harness).await;
    assert_ne!(job_chat, 1, "the worker ran the command in its own chat");
    assert_eq!(
        queries::get(harness.database(), job_chat, &job)
            .await
            .unwrap()
            .job
            .status,
        "running",
        "the command outlives the worker that started it"
    );
    std::fs::write(harness.fixture.root.join("commands/release"), "go").unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while queries::get(harness.database(), job_chat, &job)
        .await
        .unwrap()
        .job
        .status
        == "running"
    {
        assert!(tokio::time::Instant::now() < deadline, "job still running");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    harness.dispatch_twice().await;
    until!(
        harness,
        "job report at provider",
        harness
            .script
            .requests_containing("Background command report")
            > 0
    );
    assert_eq!(
        harness
            .count("select count(*) from root_reports where job_id is not null and chat_id=1 and consumed_message_id is not null")
            .await,
        1
    );
    harness.close().await;
}
