//! Protected-supervisor acceptance probes for installed hooks. They run real hook processes
//! under a non-root user-systemd supervisor, so they are ignored by default and run explicitly.
use super::*;
use crate::accepted_fixture;
use crate::{
    hooks::{self, native},
    identity::caller::AuthenticatedCaller,
    identity::Principal,
    projects::{lease, Directory},
    runs::context::AdmittedRunRequest,
    storage::db::test_support::{self, Fixture},
};
use kanto_contracts::{hooks::*, providers::wire::ToolCall, runs::AgentChatIntent};
use serde_json::json;
const NORMAL_TIMEOUT: u16 = 30;

struct Accepted {
    fixture: Fixture,
    resources: RuntimeResources,
    caller: AuthenticatedCaller,
    intent: AgentChatIntent,
    request: Option<AdmittedRunRequest>,
    project: String,
    directory: Arc<Directory>,
}
impl Drop for Accepted {
    fn drop(&mut self) {
        if !std::thread::panicking() && self.resources.handles.lifecycle.outstanding() == 0 {
            let _ = std::fs::remove_dir_all(&self.fixture.root);
        } else {
            eprintln!(
                "Retained owned hook fixture for cleanup inspection: {}",
                self.fixture.root.display()
            );
        }
    }
}
impl Accepted {
    async fn new() -> Self {
        assert_ne!(
            rustix::process::getuid().as_raw(),
            0,
            "Actual protected supervisor must run non-root."
        );
        let fixture = Fixture::sqlite().await;
        test_support::seed_user(&fixture.database, "owner").await;
        crate::storage::db::migrations::hooks::migrate(&fixture.database)
            .await
            .unwrap();
        let (resources, caller) = accepted_fixture::resources(&fixture).await;
        accepted_fixture::connect_file_account(&resources, &caller).await;
        accepted_fixture::consent(&resources, &caller, 3, 8, 60).await;
        let path = fixture.root.join("project");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("file"), "original 日本\r\n").unwrap();
        let projects = Projects::new(fixture.database.clone());
        projects.migrate().await.unwrap();
        let project = projects
            .register(caller.principal(), path.to_str().unwrap())
            .await
            .unwrap()
            .id;
        let directory = Arc::new(projects.open_frozen("owner", &project).await.unwrap());
        let intent: AgentChatIntent = serde_json::from_value(json!({
            "chat_id": 1, "prompt": "actual hook supervisor fixture",
            "workspace_id": project, "access_scope": "full_access",
            "preferred_provider_id": "custom", "preferred_model_id": "fixture",
            "preferred_account_id": "fixture",
        }))
        .unwrap();
        Self {
            fixture,
            resources,
            caller,
            intent,
            request: None,
            project,
            directory,
        }
    }
    fn request(&self) -> &AdmittedRunRequest {
        self.request
            .as_ref()
            .expect("Hook fixture is not accepted.")
    }
    async fn hook(
        &mut self,
        kind: HookEventKind,
        action: HookAction,
        timeout_seconds: u16,
        installation: &HookInstallation,
    ) -> native::NativeHooks {
        assert!(
            self.request.is_none(),
            "Hooks must be saved before acceptance."
        );
        let mut draft = hooks::tests::draft(kind);
        draft.action = action;
        // A hook for the fixture's project, so its command runs there on this computer.
        draft.scope = HookScope::Project {
            directory_id: self.project.clone(),
        };
        draft.timeout_seconds = timeout_seconds;
        draft.filter.tool_kinds = if kind == HookEventKind::BeforeTool {
            vec!["file_patch".into()]
        } else {
            vec![]
        };
        hooks::save(
            &self.caller,
            HookSaveRequest {
                id: "actual-check".into(),
                expected_revision: 0,
                mutation_id: "save".into(),
                draft,
            },
            &Default::default(),
        )
        .await
        .unwrap();
        hooks::enable(
            &self.caller,
            HookEnableRequest {
                id: "actual-check".into(),
                expected_revision: 1,
                mutation_id: "enable".into(),
                enabled: true,
            },
            installation,
        )
        .await
        .unwrap();
        // Capture hooks, original authenticated authority and the saved bounded
        // budget together through the real admission writer.
        let context = accepted_fixture::context(&self.resources, &self.caller)
            .with_hooks(self.resources.clone(), installation.clone());
        let admitted = crate::configuration::queue_saved_chat_fixture(
            &context,
            self.intent.clone(),
            "hook-run",
        )
        .await
        .unwrap();
        assert_eq!(admitted.run_id, "hook-run");
        self.request = Some(
            crate::runs::service::load_execution(&self.fixture.database, "hook-run")
                .await
                .unwrap()
                .unwrap()
                .1,
        );
        assert!(
            crate::runs::lifecycle::mark_running(&self.fixture.database, "hook-run")
                .await
                .unwrap()
        );
        crate::policy::access::require_bound(&self.fixture.database, self.request(), "hook-run", 1)
            .await
            .expect("Real hook fixture admission must authorize its effects.");
        let project = (self.project.clone(), self.directory.clone());
        lease::scope(
            Some(project.clone()),
            native::load_with_project(
                &self.resources,
                self.request(),
                "hook-run",
                installation,
                Some(project),
            ),
        )
        .await
        .unwrap()
    }
    fn python(&self, script: &str) -> HookCommand {
        HookCommand {
            executable: command::system_tool("python3")
                .unwrap()
                .to_str()
                .unwrap()
                .into(),
            arguments: vec!["-c".into(), script.into()],
            cwd: ".".into(),
            secrets: vec![],
        }
    }
    /// Runs the REAL native `file_patch` gate, so the after-edit hook sees the
    /// committed file exactly as it does for an agent edit. The file keeps its
    /// CRLF ending.
    async fn edit_file(&self, hooks: native::NativeHooks, line: &str) -> bool {
        let call = ToolCall {
            id: "formatter-edit".into(),
            name: "file_patch".into(),
            arguments: json!({
                "patch": format!("*** Begin Patch\n*** Update File: file\n@@\n-original 日本\n+{line}\n*** End Patch")
            }),
        };
        let result = native::scope(
            Some(hooks),
            lease::scope(
                Some((self.project.clone(), self.directory.clone())),
                async {
                    crate::tasks::limits::reserve_tool(&self.fixture.database, "hook-run")
                        .await
                        .unwrap();
                    Ok::<_, anyhow::Error>(
                        crate::tools::project::execute(
                            &self.fixture.database,
                            &self.resources.data_dir,
                            &self.resources.handles,
                            &self.resources.credentials,
                            self.request(),
                            1,
                            "hook-run",
                            &call,
                        )
                        .await,
                    )
                },
            ),
        )
        .await
        .unwrap();
        assert!(
            result.ok,
            "Native file_patch was refused: {}",
            result.output
        );
        result.ok
    }
    fn file_bytes(&self) -> Vec<u8> {
        std::fs::read(self.fixture.root.join("project/file")).unwrap()
    }
    async fn activity(&self) -> Vec<HookInvocationView> {
        hooks::activity(
            &self.fixture.database,
            &Principal::verified("owner".into(), "admin".into()),
            HookActivityRequest {
                hook_id: None,
                before_sequence: None,
                limit: 20,
            },
        )
        .await
        .unwrap()
        .invocations
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires protected non-root user-systemd: actual installed hooks"]
async fn real_command_check_denial_blocks_native_file_effect_and_withholds_all_process_output() {
    let mut accepted = Accepted::new().await;
    let installation = command_installation(accepted.resources.clone());
    let hooks = accepted
        .hook(
            HookEventKind::BeforeTool,
            HookAction::Check {
                check: HookCheck::Command {
                    command: accepted.python(
                        "import sys; sys.stdin.buffer.read(); print('fixture-secret-fragment'); sys.stderr.write('private diagnostic'); sys.exit(7)",
                    ),
                },
            },
            NORMAL_TIMEOUT,
            &installation,
        )
        .await;
    let call = ToolCall {
        id: "protected-edit".into(),
        name: "file_patch".into(),
        arguments: json!({"patch":"*** Begin Patch\n*** Update File: file\n@@\n-original 日本\n+must not publish\n*** End Patch"}),
    };
    let result = native::scope(
        Some(hooks),
        lease::scope(
            Some((accepted.project.clone(), accepted.directory.clone())),
            async {
                crate::tasks::limits::reserve_tool(&accepted.fixture.database, "hook-run")
                    .await
                    .unwrap();
                Ok::<_, anyhow::Error>(
                    crate::tools::project::execute(
                        &accepted.fixture.database,
                        &accepted.resources.data_dir,
                        &accepted.resources.handles,
                        &accepted.resources.credentials,
                        accepted.request(),
                        1,
                        "hook-run",
                        &call,
                    )
                    .await,
                )
            },
        ),
    )
    .await
    .unwrap();
    assert!(!result.ok);
    assert_eq!(
        std::fs::read(accepted.fixture.root.join("project/file")).unwrap(),
        "original 日本\r\n".as_bytes()
    );
    let activity = accepted.activity().await;
    assert_eq!(activity.len(), 1, "Native tool result: {}", result.output);
    assert_eq!(activity[0].state, HookInvocationState::Blocked);
    let public = serde_json::to_string(&activity).unwrap();
    assert!(!public.contains("fixture-secret-fragment") && !public.contains("private diagnostic"));
    assert_eq!(accepted.resources.handles.lifecycle.outstanding(), 0);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires protected non-root user-systemd: hook cancellation with owned process cleanup"]
async fn cancellation_of_real_running_quality_check_is_distinct_and_does_not_release_process_lease_early(
) {
    let mut accepted = Accepted::new().await;
    let installation = command_installation(accepted.resources.clone());
    let cleanup = command::Probe::new(command::Stage::Cleanup);
    accepted
        .resources
        .handles
        .lifecycle
        .install_command_probe(cleanup.clone());
    let hooks = accepted
        .hook(
            HookEventKind::BeforeSuccess,
            HookAction::Check {
                check: HookCheck::Command {
                    command: accepted.python(
                        "import os,pathlib,sys,time; sys.stdin.buffer.read(); p=pathlib.Path('starting'); p.write_text(str(os.getpid())); p.rename('started'); time.sleep(60)",
                    ),
                },
            },
            NORMAL_TIMEOUT,
            &installation,
        )
        .await;
    let job = tokio::spawn(async move {
        hooks
            .gate(hooks.lifecycle_event(HookEventKind::BeforeSuccess, None))
            .await
    });
    let until = tokio::time::Instant::now() + Duration::from_secs(15);
    let marker = accepted.fixture.root.join("project/started");
    while !marker.exists() {
        if job.is_finished() {
            match job.await.unwrap() {
                Ok(_) => panic!("Real quality check passed without starting its process."),
                Err(error) => panic!("Real quality check refused before process start: {error:#}"),
            }
        }
        assert!(
            tokio::time::Instant::now() < until,
            "Real check did not start; retain fixture/supervisor evidence."
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let pid: u32 = std::fs::read_to_string(marker).unwrap().parse().unwrap();
    let process = std::path::PathBuf::from(format!("/proc/{pid}"));
    assert!(process.exists(), "Fixture child did not stay running.");
    let directory = &accepted.directory;
    assert!(directory.mutation_lease().is_err());

    crate::runs::cancellation::request_cancellation(&accepted.fixture.database, "hook-run")
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), cleanup.reached())
        .await
        .expect("Cancelled command did not begin cleanup.");
    let child_alive = process.exists();
    let lease_unavailable = directory.mutation_lease().is_err();
    cleanup.release();
    assert!(
        child_alive,
        "Cleanup probe did not observe the running child."
    );
    assert!(
        lease_unavailable,
        "Process lease released before child cleanup."
    );

    assert!(tokio::time::timeout(Duration::from_secs(10), job)
        .await
        .unwrap()
        .unwrap()
        .is_err());
    assert_eq!(
        accepted.activity().await[0].state,
        HookInvocationState::Cancelled
    );
    assert_eq!(accepted.resources.handles.lifecycle.outstanding(), 0);
    let _lease = directory.mutation_lease().unwrap();
    assert!(
        !process.exists(),
        "Process lease released before child exit."
    );
    assert_eq!(directory.read("file").unwrap(), "original 日本\r\n");
}
/// Replaces only the captured text, so a passing hook proves the real process read stdin.
const FORMATTER: &str = "import json,sys; content=json.load(sys.stdin)['input']['content']; print(json.dumps({'schema_version':1,'formatted_content':content.replace('unformatted','formatted')}))";
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires protected non-root user-systemd: actual managed formatter process"]
async fn native_file_edit_publishes_real_formatter_output_for_closed_disk_file() {
    let mut accepted = Accepted::new().await;
    let installation = command_installation(accepted.resources.clone());
    let hooks = accepted
        .hook(
            HookEventKind::AfterFileEdit,
            HookAction::ManagedFormatter {
                command: accepted.python(FORMATTER),
            },
            NORMAL_TIMEOUT,
            &installation,
        )
        .await;
    assert!(accepted.edit_file(hooks, "unformatted 日本").await);
    assert_eq!(accepted.file_bytes(), "formatted 日本\r\n".as_bytes());
    let activity = accepted.activity().await;
    assert_eq!(activity.len(), 1);
    assert_eq!(activity[0].state, HookInvocationState::Passed);
    assert_eq!(accepted.resources.handles.lifecycle.outstanding(), 0);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires protected non-root user-systemd: formatter publication race"]
async fn newer_disk_edit_during_real_formatter_process_is_kept_as_a_conflict() {
    let mut accepted = Accepted::new().await;
    let installation = command_installation(accepted.resources.clone());
    let script = r#"import json,pathlib,sys,time
content = json.load(sys.stdin)['input']['content']
pathlib.Path('formatter-started').write_text('captured')
while not pathlib.Path('formatter-release').exists():
    time.sleep(0.01)
print(json.dumps({'schema_version':1,'formatted_content':content.replace('unformatted','formatted')}))
"#;
    let hooks = accepted
        .hook(
            HookEventKind::AfterFileEdit,
            HookAction::ManagedFormatter {
                command: accepted.python(script),
            },
            NORMAL_TIMEOUT,
            &installation,
        )
        .await;
    let external_edit = async {
        let project = accepted.fixture.root.join("project");
        tokio::time::timeout(Duration::from_secs(15), async {
            while !project.join("formatter-started").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("Real formatter did not consume its captured input.");
        // An external editor does not take Kanto's physical mutation lease.
        std::fs::write(project.join("file"), "newer 日本\r\n").unwrap();
        std::fs::write(project.join("formatter-release"), "continue").unwrap();
    };
    let (written, ()) = tokio::join!(accepted.edit_file(hooks, "unformatted 日本"), external_edit);
    assert!(written);
    assert_eq!(accepted.file_bytes(), "newer 日本\r\n".as_bytes());
    let activity = accepted.activity().await;
    assert_eq!(activity.len(), 1);
    assert_eq!(activity[0].state, HookInvocationState::Warned);
    assert_eq!(
        activity[0].summary,
        "File changed on disk. No proposed edit was applied; newer bytes retained."
    );
    assert_eq!(accepted.resources.handles.lifecycle.outstanding(), 0);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires protected non-root user-systemd: actual managed formatter process"]
async fn formatter_bad_output_or_timeout_never_overwrites_the_agent_edit() {
    const PROTOCOL: &str = "Formatter must return schema_version=1 and formatted_content JSON within the output limit. Process output is withheld; no edit published.";
    const TIMEOUT: &str =
        "Hook timed out; physical owner reports settled cleanup. Earlier effects remain.";
    for (script, seconds, summary) in [
        (
            "import sys; sys.stdin.buffer.read(); print('not a formatter response')",
            NORMAL_TIMEOUT,
            PROTOCOL,
        ),
        (
            r#"import sys; sys.stdin.buffer.read(); print('{"schema_version":2,"formatted_content":"wrong"}')"#,
            NORMAL_TIMEOUT,
            PROTOCOL,
        ),
        (
            "import pathlib,sys,time; sys.stdin.buffer.read(); pathlib.Path('timeout-started').touch(); time.sleep(30)",
            3,
            TIMEOUT,
        ),
    ] {
        let mut accepted = Accepted::new().await;
        let installation = command_installation(accepted.resources.clone());
        let hooks = accepted
            .hook(
                HookEventKind::AfterFileEdit,
                HookAction::ManagedFormatter {
                    command: accepted.python(script),
                },
                seconds,
                &installation,
            )
            .await;
        assert!(accepted.edit_file(hooks, "unformatted 日本").await);
        assert_eq!(accepted.file_bytes(), "unformatted 日本\r\n".as_bytes());
        let activity = accepted.activity().await;
        assert_eq!(activity.len(), 1);
        assert_eq!(activity[0].state, HookInvocationState::Warned);
        assert_eq!(activity[0].summary, summary);
        if summary == TIMEOUT {
            assert!(accepted.fixture.root.join("project/timeout-started").exists());
        }
        assert_eq!(accepted.resources.handles.lifecycle.outstanding(), 0);
    }
}
