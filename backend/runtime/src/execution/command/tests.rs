use super::*;

mod supervision;

#[test]
fn validates_commands_without_accepting_authority_or_environment_arguments() {
    for input in [
        json!({"command":""}),
        json!({"command":" \n"}),
        json!({"command":"a\u{0000}b"}),
        json!({"command":"true","timeout_seconds":0}),
        json!({"command":"true","timeout_seconds":1201}),
        json!({"command":"true","cwd":"../outside"}),
        json!({"command":"true","cwd":"/tmp"}),
        json!({"command":"true","cwd":""}),
        json!({"command":"x".repeat(16385)}),
    ] {
        let request: RunCommand = serde_json::from_value(input).unwrap();
        assert!(CheckedCommand::new(request).is_err());
    }
    for key in ["project", "principal", "env", "network", "sandbox", "pid"] {
        assert!(
            serde_json::from_value::<RunCommand>(json!({"command":"true",key:"arbitrary"}))
                .is_err()
        );
    }
    let request: RunCommand =
        serde_json::from_value(json!({"command":"printf 'hello\n'"})).unwrap();
    assert_eq!(request.timeout_seconds(), 120);
    assert_eq!(request.cwd, ".");
    CheckedCommand::new(request).unwrap();
}

#[tokio::test]
async fn capture_bounds_bytes_and_preserves_split_unicode() {
    let bytes = "α🐎\r\n".repeat(1000).into_bytes();
    let mut captured = Vec::new();
    assert!(capture(bytes.as_slice(), &mut captured).await.is_ok());
    assert_eq!(captured, bytes);
    let mut captured = Vec::new();
    assert!(matches!(
        capture(vec![b'x'; OUTPUT_LIMIT + 1].as_slice(), &mut captured).await,
        Err(CaptureError::Limit)
    ));
    assert_eq!(captured.len(), OUTPUT_LIMIT);
}

async fn user_scope_available() -> bool {
    if rustix::process::getuid().as_raw() == 0
        || rustix::process::getuid() != rustix::process::geteuid()
    {
        return false;
    }
    let Ok(systemd_run) = system_tool("systemd-run") else {
        return false;
    };
    let mut command = supervisor(&systemd_run);
    command.args(["--user", "--scope", "--quiet", "--collect", "--", "true"]);
    command.status().await.is_ok_and(|status| status.success())
}

#[tokio::test]
async fn background_host_masks_split_saved_secret_in_log_and_final_report() {
    use crate::{
        credentials::named::NamedSecrets,
        identity::Principal,
        resources::RuntimeResources,
        storage::{db::test_support, installed::DurableStore},
    };
    use kanto_contracts::secrets::{
        SaveSecretRequest, SecretConsumer, SecretDefinition, SecretInput,
    };

    if std::env::var_os("KANTO_TEST_USER_SCOPE").is_none() {
        eprintln!("UNVERIFIED GATE background host output: set KANTO_TEST_USER_SCOPE=1 to exercise user scope capture");
        return;
    }
    assert!(
        user_scope_available().await,
        "A working user scope is required"
    );
    let fixture = test_support::Fixture::sqlite().await;
    let database = &fixture.database;
    test_support::seed_user(database, "owner").await;
    crate::storage::db::queries::runs::submissions::fixture::insert_agent_run(
        database, "run", 1, "{}",
    )
    .await
    .unwrap();
    let store = DurableStore::from_test_database(database.clone(), fixture.root.clone());
    let resources = RuntimeResources::from_store(store, &fixture.root).unwrap();
    let secrets = NamedSecrets::new(database.clone(), resources.credentials.clone());
    let principal = Principal::verified("owner".into(), "admin".into());
    // Longer than a pipe read, so the runner must mask it across chunks.
    let value = "a".repeat(4096) + &"b".repeat(4097);
    let secret = secrets
        .save(
            &principal,
            SaveSecretRequest {
                id: "fixture-token".into(),
                expected_revision: None,
                definition: SecretDefinition {
                    owner: kanto_contracts::secrets::SecretOwner::You,
                    metadata: None,
                    name: "FIXTURE_TOKEN".into(),
                    expires_at: None,
                    consumers: vec![SecretConsumer::shell()],
                },
                replacement: Some(SecretInput::new(value)),
            },
            1,
        )
        .await
        .unwrap()
        .reference;
    let lease = File::open(&fixture.root).unwrap();
    let request = CheckedCommand::new(RunCommand {
        command: r#"printf 'before '; printf '%s' "${FIXTURE_TOKEN%%b*}"; printf '%s after\n' "${FIXTURE_TOKEN##*a}""#.into(),
        cwd: ".".into(),
        background: true,
        timeout_seconds: Some(15),
        notify: None,
    })
    .unwrap();
    let lifecycle = resources.handles.lifecycle.clone();
    let invoke = request.clone();
    let id = jobs::start(
        database,
        &resources.handles,
        1,
        "run",
        "owner",
        request.request(),
        move |mut stopped| async move {
            let names = ["FIXTURE_TOKEN".to_owned()];
            let resolver = secrets.clone();
            let report = run_authorized_with_secrets(
                &lifecycle,
                lease,
                &invoke,
                async move {
                    resolver
                        .command_environment("owner", None, &names, None)
                        .await
                },
                Arc::new(|| Box::pin(std::future::ready(Ok(())))),
                engine::host(),
                async move {
                    stopped.wait_for(|stop| *stop).await?;
                    Ok(())
                },
            )
            .await?;
            // The job owner cannot publish the exit until this callback returns.
            secrets.revoke(&principal, &secret, 2).await?;
            Ok(report)
        },
    )
    .await
    .unwrap();
    tokio::time::timeout(
        Duration::from_secs(30),
        jobs::settle_subtree(database, &resources.handles, "run", false),
    )
    .await
    .unwrap()
    .unwrap();

    let log = fixture
        .root
        .join("background-jobs")
        .join(format!("{id}.log"));
    assert_eq!(
        tokio::fs::read(log).await.unwrap(),
        b"before [REDACTED] after\n"
    );
    let report: String = sqlx::query_scalar(
        "select content from root_reports where job_id=$1 and outcome='completed'",
    )
    .bind(&id)
    .fetch_one(database.sqlite_pool().unwrap())
    .await
    .unwrap();
    assert!(report.ends_with("\nbefore [REDACTED] after"));
}

/// Runtime shutdown must stop an in-flight project command through its own
/// cleanup path and confirm the systemd scope is gone, without the caller
/// having to await the command first. The probe requires an explicit
/// `KANTO_TEST_USER_SCOPE=1` so a host without user systemd scopes reports the
/// native cleanup gate as unverified instead of silently passing; when the
/// probe is explicitly required and the host cannot provide scopes, it fails.
#[tokio::test]
async fn runtime_stop_cancels_owned_command_and_confirms_scope_cleanup() {
    if std::env::var_os("KANTO_TEST_USER_SCOPE").is_none() {
        eprintln!(
            "UNVERIFIED GATE runtime_stop_cancels_owned_command_and_confirms_scope_cleanup: set KANTO_TEST_USER_SCOPE=1 on a non-root host with working user systemd scopes to exercise native scope cleanup; not run"
        );
        return;
    }
    assert!(
        user_scope_available().await,
        "KANTO_TEST_USER_SCOPE=1 requires working user systemd scopes; native command cleanup remains unverified on this host"
    );
    let root = std::env::temp_dir().join(format!(
        "kanto-command-stop-{:032x}",
        rand::random::<u128>()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let lease = File::open(&root).unwrap();
    lease.try_lock().unwrap();
    let marker = root.join("command-started");
    let request = RunCommand {
        command: format!("touch '{}'; sleep 30", marker.display()),
        cwd: ".".into(),
        timeout_seconds: Some(120),
        background: false,
        notify: None,
    };
    let lifecycle = RuntimeLifecycle::new_shared();
    let stopped = {
        let lifecycle = lifecycle.clone();
        async move {
            lifecycle.wait_for_stop().await;
            Ok::<(), anyhow::Error>(())
        }
    };
    let caller = tokio::spawn({
        let lifecycle = lifecycle.clone();
        async move { run(&lifecycle, lease, &request, stopped).await }
    });
    let started = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while !marker.exists() {
        assert!(
            tokio::time::Instant::now() < started,
            "the fixture command never started"
        );
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }

    lifecycle.request_stop();
    // The caller is deliberately not awaited first: shutdown must own the
    // effect task and wait for its scope cleanup itself.
    let report = lifecycle.shutdown(std::time::Duration::from_secs(10)).await;
    assert!(report.admission_quiesced);
    assert_eq!(
        report.effects_aborted, 0,
        "scope cleanup joined, not aborted"
    );
    assert_eq!(report.unjoined, 0);
    assert!(
        report.clean(),
        "unexpected owned shutdown report: {report:?}"
    );
    assert_eq!(lifecycle.outstanding(), 0);

    let result = caller.await.unwrap().unwrap();
    assert_eq!(result.outcome.status, CommandStatus::Cancelled);
    assert!(
        result.outcome.cleanup_confirmed,
        "cancelled command must confirm its scope cleanup: {}",
        result.detail.as_deref().unwrap_or_default()
    );

    // A separate runtime on the same executor is unaffected: after A's gate
    // closed and its physical scope cleaned up, B still owns a real command.
    let second_root =
        std::env::temp_dir().join(format!("kanto-command-b-{:032x}", rand::random::<u128>()));
    std::fs::create_dir_all(&second_root).unwrap();
    let second_lease = File::open(&second_root).unwrap();
    second_lease.try_lock().unwrap();
    let second = RuntimeLifecycle::new_shared();
    let second_request = RunCommand {
        command: "printf runtime-b".into(),
        cwd: ".".into(),
        timeout_seconds: Some(10),
        background: false,
        notify: None,
    };
    let second_result = run(
        &second,
        second_lease,
        &second_request,
        std::future::pending::<anyhow::Result<()>>(),
    )
    .await
    .unwrap();
    assert!(
        second_result.ok(),
        "B must still complete its own owned command: {}",
        second_result.detail.as_deref().unwrap_or_default()
    );
    assert_eq!(second.outstanding(), 0, "B's effect task joined");
    assert!(second.try_admit().is_some(), "B never closed its gate");
    let _ = std::fs::remove_dir_all(&second_root);
    let _ = std::fs::remove_dir_all(&root);
}

/// Once the runtime gate closes, a new project command is refused before any
/// supervisor or scope exists: the caller reports "no command started" with a
/// confirmed trivially clean outcome, and no owned effect is registered.
#[tokio::test]
async fn stopped_runtime_refuses_to_start_a_new_project_command() {
    if rustix::process::getuid().as_raw() == 0
        || rustix::process::getuid() != rustix::process::geteuid()
    {
        eprintln!("stopped_runtime_refuses_to_start_a_new_project_command: requires a non-root backend user; not run");
        return;
    }
    let root = std::env::temp_dir().join(format!(
        "kanto-command-refused-{:032x}",
        rand::random::<u128>()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let marker = root.join("must-not-exist");
    let lease = File::open(&root).unwrap();
    lease.try_lock().unwrap();
    let request = RunCommand {
        command: format!("touch '{}'", marker.display()),
        cwd: ".".into(),
        timeout_seconds: Some(30),
        background: false,
        notify: None,
    };
    let lifecycle = RuntimeLifecycle::new_shared();
    lifecycle.request_stop();
    // The caller's cancellation never resolves; refusal must come from the
    // runtime gate itself, before the supervisor or systemd scope is spawned.
    let result = run(
        &lifecycle,
        lease,
        &request,
        std::future::pending::<anyhow::Result<()>>(),
    )
    .await
    .unwrap();
    assert_eq!(result.outcome.status, CommandStatus::Cancelled);
    assert!(result.outcome.cleanup_confirmed);
    assert!(result.outcome.scope.starts_with("kanto-command-"));
    assert!(result
        .detail
        .as_deref()
        .is_some_and(|detail| detail.contains("No command started")));
    assert!(!marker.exists(), "the refused command must never run");
    assert_eq!(lifecycle.outstanding(), 0);
    let _ = std::fs::remove_dir_all(&root);
}
