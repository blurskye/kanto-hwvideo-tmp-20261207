//! Real stored Running/WorkspaceWrite dispatch with deterministic per-runtime waits.
//! No providers, shell, PTY, selected UI state or canonical data.
use super::*;
use crate::{
    projects::{
        effect::{Probe, Stage},
        lease, Projects,
    },
    storage::db::{
        queries::runs,
        test_support::{self, Fixture},
    },
};
use kanto_contracts::runs::{access::AccessScope, AgentChatIntent};
use serde_json::json;
use std::{path::PathBuf, sync::Arc, time::Duration};

struct TestProject {
    handles: RuntimeHandles,
    credential_store: crate::credentials::store::CredentialStore,
    credentials: crate::credentials::CredentialCustody,
    request: AdmittedRunRequest,
    resources: crate::resources::RuntimeResources,
    caller: crate::identity::caller::AuthenticatedCaller,
    intent: AgentChatIntent,
    run: String,
    id: String,
    directory: Arc<crate::projects::Directory>,
    path: PathBuf,
    fixture: Fixture,
}
impl TestProject {
    async fn new() -> Self {
        let mut fixture = Self::unaccepted().await;
        fixture
            .accept("effect-run", AccessScope::WorkspaceWrite)
            .await;
        fixture
    }

    // Hook/tool configuration must be saved BEFORE acceptance. No recapture of
    // current definitions into an already accepted run is permitted.
    async fn unaccepted() -> Self {
        let fixture = Fixture::sqlite().await;
        let path = fixture.root.join("project");
        Self::unaccepted_at(fixture, path).await
    }

    async fn unaccepted_at(fixture: Fixture, path: PathBuf) -> Self {
        test_support::seed_user(&fixture.database, "owner").await;
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("file"), "original 日本\r\n").unwrap();
        let (resources, caller) = accepted_fixture::resources(&fixture).await;
        accepted_fixture::connect_file_account(&resources, &caller).await;
        accepted_fixture::consent(&resources, &caller, 3, 8, 60).await;
        let projects = Projects::new(fixture.database.clone());
        projects.migrate().await.unwrap();
        let grant = projects
            .register(caller.principal(), path.to_str().unwrap())
            .await
            .unwrap();
        let directory = Arc::new(projects.open_frozen("owner", &grant.id).await.unwrap());
        let intent: AgentChatIntent = serde_json::from_value(json!({
            "chat_id": 1, "prompt": "bounded file edit", "access_scope": "workspace_write", "workspace_id": grant.id,
            "preferred_provider_id":"custom", "preferred_model_id":"fixture", "preferred_account_id":"fixture",
        })).unwrap();
        let request = crate::runs::admission::prepare_agent_chat(
            &fixture.database,
            &fixture.root,
            &resources.credential_store,
            &resources.credentials,
            &resources.handles,
            caller.principal(),
            intent.clone(),
            crate::runs::admission::AdmissionScope::Conversation,
        )
        .await
        .unwrap()
        .request;
        let credential_store = resources.credential_store.clone();
        let credentials = resources.credentials.clone();
        let handles = resources.handles.clone();
        Self {
            handles,
            credential_store,
            credentials,
            request,
            resources,
            caller,
            intent,
            run: "effect-run".into(),
            id: grant.id,
            directory,
            path,
            fixture,
        }
    }

    async fn accept(&mut self, run: &str, scope: AccessScope) {
        self.intent.access_scope = scope;
        self.request =
            accepted_fixture::queue(&self.resources, &self.caller, self.intent.clone(), run).await;
        self.run = run.into();
        assert!(
            crate::runs::lifecycle::mark_running(&self.fixture.database, run)
                .await
                .unwrap()
        );
    }

    fn dispatch(
        &self,
        direct: bool,
        owner: Option<Arc<crate::runs::coordinator::RunOwner>>,
    ) -> tokio::task::JoinHandle<ProjectToolResult> {
        let call = ToolCall {
            id: "test-file_patch".into(),
            name: "file_patch".into(),
            arguments: json!({"patch":"*** Begin Patch\n*** Update File: file\n@@\n-original 日本\n+changed\n*** End Patch"}),
        };
        self.dispatch_call(direct, call, owner)
    }
    fn dispatch_call(
        &self,
        direct: bool,
        call: ToolCall,
        owner: Option<Arc<crate::runs::coordinator::RunOwner>>,
    ) -> tokio::task::JoinHandle<ProjectToolResult> {
        tokio::spawn(self.dispatch_future(direct, call, owner))
    }
    // The exact original task body also exposes its layout to allocation-only
    // probes. All caller/resource/project/guard capture remains unchanged.
    fn dispatch_future(
        &self,
        direct: bool,
        call: ToolCall,
        owner: Option<Arc<crate::runs::coordinator::RunOwner>>,
    ) -> impl std::future::Future<Output = ProjectToolResult> + Send + 'static {
        let database = self.fixture.database.clone();
        let root = self.fixture.root.clone();
        let handles = self.handles.clone();
        let credential_store = self.credential_store.clone();
        let credentials = self.credentials.clone();
        let request = self.request.clone();
        let project = (self.id.clone(), Arc::clone(&self.directory));
        let resources = self.resources.clone();
        let run = self.run.clone();
        async move {
            lease::scope_run_owner(
                owner,
                Box::pin(lease::scope(
                    Some(project.clone()),
                    Box::pin(async move {
                        let installation = hook_tests::installed();
                        let hooks = Box::pin(crate::hooks::native::load_with_project(
                            &resources,
                            &request,
                            &run,
                            &installation,
                            Some(project),
                        ))
                        .await
                        .unwrap();
                        crate::hooks::native::scope(Some(hooks), async move {
                            let result = if direct {
                                // The normal orchestrator owns this debit. The direct
                                // project-owner seam consumes the SAME accepted ledger.
                                crate::tasks::limits::reserve_tool(&database, &run)
                                    .await
                                    .unwrap();
                                execute(
                                    &database,
                                    &root,
                                    &handles,
                                    &credentials,
                                    &request,
                                    request.chat_id,
                                    &run,
                                    &call,
                                )
                                .await
                            } else {
                                crate::tools::orchestrator::execute_in_store(
                                    &database,
                                    &root,
                                    &credential_store,
                                    &credentials,
                                    &handles,
                                    &request,
                                    request.chat_id,
                                    &run,
                                    0,
                                    &call,
                                    &[],
                                    crate::tools::web_fetch::public_only,
                                )
                                .await
                            };
                            Ok::<_, anyhow::Error>(result)
                        })
                        .await
                    }),
                )),
            )
            .await
            .unwrap()
        }
    }
    fn bytes(&self) -> String {
        std::fs::read_to_string(self.path.join("file")).unwrap()
    }
}

use crate::accepted_fixture;
mod allocation_tests;
mod code_tools_tests;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod format_tests;
mod hook_tests;
mod media_tests;
mod permission_tests;

struct Release(Arc<Probe>);
impl Drop for Release {
    fn drop(&mut self) {
        self.0.release();
    }
}
// Wait on the probe itself; the timeout only catches a dispatch that never
// reaches its checkpoint, which can be delayed by DB and blocking-pool work.
const EFFECT_TEST_WAIT: Duration = Duration::from_secs(30);

async fn reached(probe: &Probe) {
    tokio::time::timeout(EFFECT_TEST_WAIT, probe.reached())
        .await
        .expect("dispatch reached the real wait");
}

#[derive(Clone, Copy, Debug)]
enum Revocation {
    Cancel,
    Principal,
    Grant,
    Stop,
}
async fn revoke(fixture: &TestProject, change: Revocation) {
    match change {
        Revocation::Cancel => {
            assert!(crate::runs::cancellation::request_cancellation(
                &fixture.fixture.database,
                "effect-run"
            )
            .await
            .unwrap());
        }
        Revocation::Principal => {
            test_support::execute(
                &fixture.fixture.database,
                "update users set enabled=false where id='owner'",
            )
            .await
            .unwrap();
        }
        Revocation::Grant => {
            test_support::execute(
                &fixture.fixture.database,
                "delete from workspaces where principal_id='owner'",
            )
            .await
            .unwrap();
        }
        Revocation::Stop => fixture.handles.lifecycle.request_stop(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_running_mutations_recheck_all_authority_after_capacity_and_directory_contention() {
    for stage in [Stage::CapacityWait, Stage::LeaseWait] {
        for direct in [false, true] {
            for revocation in [
                Revocation::Cancel,
                Revocation::Principal,
                Revocation::Grant,
                Revocation::Stop,
            ] {
                let fixture = TestProject::new().await;
                assert_eq!(
                    fixture.request.access_scope,
                    Some(AccessScope::WorkspaceWrite)
                );
                let capacity = if stage == Stage::CapacityWait {
                    Some(fixture.handles.lifecycle.hold_file_effect_capacity().await)
                } else {
                    None
                };
                let lease = if stage == Stage::LeaseWait {
                    Some(fixture.directory.mutation_lease().unwrap())
                } else {
                    None
                };
                let probe = Probe::new(stage);
                let release = Release(Arc::clone(&probe));
                fixture
                    .handles
                    .lifecycle
                    .install_file_effect_probe(Arc::clone(&probe));
                let job = fixture.dispatch(direct, None);
                reached(&probe).await;
                revoke(&fixture, revocation).await;
                drop(capacity);
                drop(lease);
                drop(release);
                let result = tokio::time::timeout(Duration::from_secs(5), job)
                    .await
                    .unwrap()
                    .unwrap();
                assert!(
                    !result.ok,
                    "{stage:?}/direct={direct}/{revocation:?}: {}",
                    result.output
                );
                assert_eq!(fixture.bytes(), "original 日本\r\n");
                assert_eq!(fixture.handles.lifecycle.outstanding(), 0);
                assert!(fixture
                    .handles
                    .lifecycle
                    .shutdown(Duration::ZERO)
                    .await
                    .clean());
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revoked_waiting_to_begin_settles_even_without_releasing_capacity_or_mutation_lease() {
    for stage in [Stage::CapacityWait, Stage::LeaseWait] {
        for revocation in [
            Revocation::Cancel,
            Revocation::Principal,
            Revocation::Grant,
            Revocation::Stop,
        ] {
            let fixture = TestProject::new().await;
            let capacity = if stage == Stage::CapacityWait {
                Some(fixture.handles.lifecycle.hold_file_effect_capacity().await)
            } else {
                None
            };
            let lease = if stage == Stage::LeaseWait {
                Some(fixture.directory.mutation_lease().unwrap())
            } else {
                None
            };
            let probe = Probe::new(stage);
            let release = Release(Arc::clone(&probe));
            fixture
                .handles
                .lifecycle
                .install_file_effect_probe(Arc::clone(&probe));
            let job = fixture.dispatch(false, None);
            reached(&probe).await;
            revoke(&fixture, revocation).await;
            drop(release); // release only the handshake, not the real contention
            let result = tokio::time::timeout(Duration::from_secs(5), job)
                .await
                .unwrap()
                .unwrap();
            assert!(
                !result.ok,
                "waiting is cancelable, not Settle-through-to-a-new-effect"
            );
            assert_eq!(fixture.bytes(), "original 日本\r\n");
            assert_eq!(fixture.handles.lifecycle.outstanding(), 0);
            drop(capacity);
            drop(lease);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropping_waiting_run_dispatch_never_starts_a_mutation() {
    let fixture = TestProject::new().await;
    let lease = fixture.directory.mutation_lease().unwrap();
    let probe = Probe::new(Stage::LeaseWait);
    let release = Release(Arc::clone(&probe));
    fixture
        .handles
        .lifecycle
        .install_file_effect_probe(Arc::clone(&probe));
    let job = fixture.dispatch(false, None);
    reached(&probe).await;
    job.abort();
    assert!(job.await.unwrap_err().is_cancelled());
    drop(lease);
    drop(release);
    let report = fixture
        .handles
        .lifecycle
        .shutdown(Duration::from_secs(5))
        .await;
    assert!(
        report.clean(),
        "waiting physical owner settles without mutation: {report:?}"
    );
    assert_eq!(fixture.bytes(), "original 日本\r\n");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn begun_run_mutation_settles_after_async_abort_and_keeps_run_owner_claim() {
    for direct in [false, true] {
        let fixture = TestProject::new().await;
        let owner =
            crate::runs::coordinator::try_acquire_run_owner(&fixture.fixture.root, "effect-run")
                .unwrap()
                .unwrap();
        let probe = Probe::new(Stage::Begun);
        let release = Release(Arc::clone(&probe));
        fixture
            .handles
            .lifecycle
            .install_file_effect_probe(Arc::clone(&probe));
        let job = fixture.dispatch(direct, Some(owner));
        reached(&probe).await;
        job.abort();
        assert!(job.await.unwrap_err().is_cancelled());
        assert_eq!(fixture.handles.lifecycle.outstanding(), 1);
        let report = fixture.handles.lifecycle.shutdown(Duration::ZERO).await;
        assert!(!report.clean());
        assert_eq!(report.unjoined, 1);
        assert_eq!(report.effects_aborted, 1);
        assert!(
            !report.admission_quiesced,
            "physical begin admission remains held"
        );
        assert!(crate::runs::coordinator::try_acquire_run_owner(
            &fixture.fixture.root,
            "effect-run"
        )
        .unwrap()
        .is_none());
        assert_eq!(fixture.bytes(), "original 日本\r\n");
        drop(release);
        let settled = fixture
            .handles
            .lifecycle
            .shutdown(Duration::from_secs(5))
            .await;
        assert_eq!(settled.unjoined, 0);
        assert!(settled.admission_quiesced);
        assert_eq!(
            fixture.bytes(),
            "changed\r\n",
            "a begun mutation is settled, not abandoned"
        );
        assert!(crate::runs::coordinator::try_acquire_run_owner(
            &fixture.fixture.root,
            "effect-run"
        )
        .unwrap()
        .is_some());
    }
}
