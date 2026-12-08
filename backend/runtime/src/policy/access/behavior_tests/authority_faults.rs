//! Positive native scope plus original-session fault/race probes.
use super::{accepted_fixture, call, native_effect_fixture, original_fixture, require_bound};
use crate::{
    projects::{
        effect::{Probe, Stage},
        Projects,
    },
    storage::db::{queries::runs, test_support::Fixture},
};
use kanto_contracts::{
    hooks::*,
    runs::{access::AccessScope, AgentChatIntent},
};
use serde_json::json;
use std::{sync::Arc, time::Duration};

const ORIGINAL: &str = "original 日本\r\n👩‍💻 é ▎\rlone CR\nfinal newline\n";
const CHANGED: &str = "changed 日本\r\n👩‍💻 é ▎\rlone CR\nfinal newline\n";

/// A patch that replaces ORIGINAL's first line, keeping its CRLF ending.
fn first_line(line: &str) -> serde_json::Value {
    json!({"patch": format!("*** Begin Patch\n*** Update File: file\n@@\n-original 日本\n+{line}\n*** End Patch")})
}

#[tokio::test]
async fn fresh_equal_login_never_revives_original_policy_authority_or_rewrites_snapshot() {
    let fixture = Fixture::sqlite().await;
    let original = original_fixture::Original::new(&fixture).await;
    let request = original
        .running(AccessScope::ReadOnly, "original-login")
        .await;
    let snapshot = request.encode_snapshot().unwrap();
    assert!(
        require_bound(&fixture.database, &request, "original-login", 1)
            .await
            .is_ok()
    );
    original
        .resources
        .store
        .identity()
        .revoke_session(&original.token)
        .await
        .unwrap();
    let session = original
        .resources
        .store
        .identity()
        .issue_session("owner", crate::storage::unix_timestamp().unwrap() as i64)
        .await
        .unwrap();
    let fresh = crate::identity::caller::AuthenticatedCaller::from_session(
        original.resources.clone(),
        session.token,
    )
    .await
    .unwrap();
    fresh.verify().await.unwrap();
    assert!(
        require_bound(&fixture.database, &request, "original-login", 1)
            .await
            .is_err()
    );
    assert_eq!(
        runs::agent_run_execution(&fixture.database, "original-login")
            .await
            .unwrap()
            .unwrap()
            .1,
        snapshot
    );
    assert_eq!(request.access_scope(), Some(AccessScope::ReadOnly));
    assert_eq!(original.resources.handles.lifecycle.outstanding(), 0);
    assert!(original
        .resources
        .shutdown_owned_work(Duration::from_secs(5))
        .await
        .clean());
    std::fs::remove_dir_all(&fixture.root).unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn original_native_scope_runs_saved_required_file_check_then_denies_missing_check_target() {
    let fixture = Fixture::sqlite().await;
    let original = original_fixture::Original::new(&fixture).await;
    let path = fixture.root.join("project");
    std::fs::create_dir(&path).unwrap();
    std::fs::write(path.join("file"), ORIGINAL).unwrap();
    std::fs::write(path.join("required-marker"), "actual check input").unwrap();
    let grant = Projects::new(fixture.database.clone())
        .register(original.caller.principal(), path.to_str().unwrap())
        .await
        .unwrap();
    let context = original
        .resources
        .run_context()
        .with_authenticated_admission(original.caller.clone());
    let installation = context
        .admission_hook_installation()
        .unwrap()
        .unwrap()
        .clone();
    let mut draft = crate::hooks::tests::draft(HookEventKind::BeforeTool);
    draft.filter.tool_kinds = vec!["file_patch".into()];
    draft.action = HookAction::Check {
        check: HookCheck::FileExists {
            directory_id: grant.id.clone(),
            path: "required-marker".into(),
        },
    };
    let saved = crate::hooks::save(
        &original.caller,
        HookSaveRequest {
            id: "original-file-check".into(),
            expected_revision: 0,
            mutation_id: "original-check-save".into(),
            draft,
        },
        &Default::default(),
    )
    .await
    .unwrap();
    assert!(!saved.enabled, "saving must not enable a hook");
    crate::hooks::enable(
        &original.caller,
        HookEnableRequest {
            id: saved.id,
            expected_revision: saved.revision,
            mutation_id: "original-check-enable".into(),
            enabled: true,
        },
        &installation,
    )
    .await
    .unwrap();
    for (run, expected) in [("check-present", true), ("check-missing", false)] {
        if !expected {
            std::fs::remove_file(path.join("required-marker")).unwrap();
        }
        let intent: AgentChatIntent = serde_json::from_value(json!({"chat_id":1,
            "prompt":"bounded checked file edit", "workspace_id":grant.id, "access_scope":"workspace_write",
            "preferred_provider_id":"custom", "preferred_model_id":"fixture", "preferred_account_id":"fixture"
        })).unwrap();
        let request =
            accepted_fixture::queue(&original.resources, &original.caller, intent, run).await;
        assert!(crate::runs::lifecycle::mark_running(&fixture.database, run)
            .await
            .unwrap());
        let write = call(
            "file_patch",
            first_line(if expected {
                "changed 日本"
            } else {
                "must not publish"
            }),
        );
        let result = native_effect_fixture::scope(
            &original.resources,
            &original.caller,
            &request,
            run,
            async {
                Ok(crate::tools::orchestrator::execute_in_store(
                    &fixture.database,
                    &fixture.root,
                    &original.resources.credential_store,
                    &original.resources.credentials,
                    &original.resources.handles,
                    &request,
                    1,
                    run,
                    0,
                    &write,
                    &[],
                    crate::tools::web_fetch::public_only,
                )
                .await)
            },
        )
        .await
        .unwrap();
        assert_eq!(result.ok, expected, "{}", result.output);
        assert_eq!(
            std::fs::read(path.join("file")).unwrap(),
            CHANGED.as_bytes()
        );
        let activity = crate::hooks::activity(
            &fixture.database,
            original.caller.principal(),
            HookActivityRequest {
                hook_id: Some("original-file-check".into()),
                before_sequence: None,
                limit: 20,
            },
        )
        .await
        .unwrap();
        assert!(activity
            .invocations
            .iter()
            .any(|invocation| invocation.run_id.as_deref() == Some(run)
                && invocation.state
                    == if expected {
                        HookInvocationState::Passed
                    } else {
                        HookInvocationState::Blocked
                    }));
        crate::runs::lifecycle::settle(
            &fixture.database,
            run,
            crate::runs::lifecycle::TerminalStatus::Interrupted,
            Some("Only the actual checked file effect was probed; no model completion claimed."),
        )
        .await
        .unwrap();
    }
    assert_eq!(original.resources.handles.lifecycle.outstanding(), 0);
    assert!(original
        .resources
        .shutdown_owned_work(Duration::from_secs(5))
        .await
        .clean());
    std::fs::remove_dir_all(&fixture.root).unwrap();
}

#[cfg(unix)]
struct Release(Arc<Probe>);
#[cfg(unix)]
impl Drop for Release {
    fn drop(&mut self) {
        self.0.release();
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revoked_original_session_after_physical_capacity_or_lease_wait_denies_equal_login() {
    for stage in [Stage::CapacityWait, Stage::LeaseWait] {
        let fixture = Fixture::sqlite().await;
        let original = original_fixture::Original::new(&fixture).await;
        let path = fixture.root.join("project");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("file"), ORIGINAL).unwrap();
        let projects = Projects::new(fixture.database.clone());
        let grant = projects
            .register(original.caller.principal(), path.to_str().unwrap())
            .await
            .unwrap();
        let directory = projects.open_frozen("owner", &grant.id).await.unwrap();
        let intent: AgentChatIntent = serde_json::from_value(json!({"chat_id":1,
            "prompt":"bounded original file edit", "workspace_id":grant.id, "access_scope":"workspace_write",
            "preferred_provider_id":"custom", "preferred_model_id":"fixture", "preferred_account_id":"fixture"
        })).unwrap();
        let request = accepted_fixture::queue(
            &original.resources,
            &original.caller,
            intent,
            "waiting-session",
        )
        .await;
        assert!(
            crate::runs::lifecycle::mark_running(&fixture.database, "waiting-session")
                .await
                .unwrap()
        );
        let snapshot = request.encode_snapshot().unwrap();
        let capacity = if stage == Stage::CapacityWait {
            Some(
                original
                    .resources
                    .handles
                    .lifecycle
                    .hold_file_effect_capacity()
                    .await,
            )
        } else {
            None
        };
        let lease = if stage == Stage::LeaseWait {
            Some(directory.mutation_lease().unwrap())
        } else {
            None
        };
        let probe = Probe::new(stage);
        let release = Release(probe.clone());
        original
            .resources
            .handles
            .lifecycle
            .install_file_effect_probe(probe.clone());
        let resources = original.resources.clone();
        let caller = original.caller.clone();
        let captured = request.clone();
        let job = tokio::spawn(async move {
            let write = call("file_patch", first_line("changed 日本"));
            native_effect_fixture::scope(&resources, &caller, &captured, "waiting-session", async {
                Ok(crate::tools::orchestrator::execute_in_store(
                    &resources.store.database,
                    &resources.data_dir,
                    &resources.credential_store,
                    &resources.credentials,
                    &resources.handles,
                    &captured,
                    1,
                    "waiting-session",
                    0,
                    &write,
                    &[],
                    crate::tools::web_fetch::public_only,
                )
                .await)
            })
            .await
        });
        tokio::time::timeout(Duration::from_secs(5), probe.reached())
            .await
            .expect("original dispatch reached its physical wait");
        original
            .resources
            .store
            .identity()
            .revoke_session(&original.token)
            .await
            .unwrap();
        let session = original
            .resources
            .store
            .identity()
            .issue_session("owner", crate::storage::unix_timestamp().unwrap() as i64)
            .await
            .unwrap();
        let fresh = crate::identity::caller::AuthenticatedCaller::from_session(
            original.resources.clone(),
            session.token,
        )
        .await
        .unwrap();
        fresh.verify().await.unwrap();
        drop(capacity);
        drop(lease);
        drop(release);
        let result = tokio::time::timeout(Duration::from_secs(5), job)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(!result.ok, "{stage:?}: {}", result.output);
        assert_eq!(
            std::fs::read(path.join("file")).unwrap(),
            ORIGINAL.as_bytes()
        );
        assert_eq!(
            runs::agent_run_execution(&fixture.database, "waiting-session")
                .await
                .unwrap()
                .unwrap()
                .1,
            snapshot
        );
        assert!(
            require_bound(&fixture.database, &request, "waiting-session", 1)
                .await
                .is_err()
        );
        assert_eq!(original.resources.handles.lifecycle.outstanding(), 0);
        assert!(original
            .resources
            .shutdown_owned_work(Duration::from_secs(5))
            .await
            .clean());
        std::fs::remove_dir_all(&fixture.root).unwrap();
    }
}
