use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::sync::oneshot;

#[test]
fn manager_observation_requires_one_complete_bounded_version_property() {
    for version in ["Version=260.2\n", "Version=260.2 (distribution build)\n"] {
        validate_supervisor_version(version.as_bytes()).unwrap();
    }
    for bytes in [
        b"".as_slice(),
        b"Version=\n",
        b"Version=   \n",
        b"Version=260.2",
        b"Version=260.2\r\n",
        b"Version=260.2\nVersion=260.2\n",
        b"Version=260.2\nActiveState=active\n",
        b"Version=260.2\0\n",
        b"Version=\xff\n",
        b"Failed to connect to user bus: Permission denied\n",
    ] {
        assert!(validate_supervisor_version(bytes).is_err(), "{bytes:?}");
    }
    let oversized = format!("Version={}\n", "x".repeat(SUPERVISOR_PROBE_LIMIT));
    assert!(validate_supervisor_version(oversized.as_bytes()).is_err());
}

#[tokio::test]
async fn already_cancelled_never_polls_preflight_or_repolls_completed_stop() {
    let polls = AtomicUsize::new(0);
    let cancelled = std::future::poll_fn(|_| {
        assert_eq!(polls.fetch_add(1, Ordering::SeqCst), 0);
        std::task::Poll::Ready(Ok(()))
    });
    tokio::pin!(cancelled);
    let allowed = prepare_spawn(cancelled.as_mut(), async {
        panic!("no supervisor probe is admitted after an already-observed stop");
    })
    .await
    .unwrap();
    assert!(!allowed);
    assert_eq!(polls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn failed_preflight_never_admits_a_project_spawn() {
    let cancelled = std::future::pending::<Result<()>>();
    tokio::pin!(cancelled);
    let result = prepare_spawn(cancelled.as_mut(), async {
        anyhow::bail!("supervisor observation denied")
    })
    .await;
    assert!(result
        .unwrap_err()
        .to_string()
        .contains("observation denied"));
}

#[tokio::test]
async fn pending_stop_future_is_retained_after_successful_preflight() {
    let (stop, stopped) = oneshot::channel::<Result<()>>();
    let starts = AtomicUsize::new(0);
    let cancelled = async {
        starts.fetch_add(1, Ordering::SeqCst);
        stopped.await.unwrap()
    };
    tokio::pin!(cancelled);
    assert!(prepare_spawn(cancelled.as_mut(), async { Ok(()) })
        .await
        .unwrap());
    stop.send(Err(anyhow::anyhow!("authority revoked")))
        .unwrap();
    assert_eq!(
        cancelled.await.unwrap_err().to_string(),
        "authority revoked"
    );
    assert_eq!(starts.load(Ordering::SeqCst), 1, "stop was never recreated");
}

#[tokio::test]
async fn stop_during_preflight_waits_for_probe_settlement_then_denies_spawn() {
    for probe_fails in [false, true] {
        let (stop, stopped) = oneshot::channel::<Result<()>>();
        let (settle, settled) = oneshot::channel();
        let reaped = AtomicBool::new(false);
        let cancelled = async { stopped.await.unwrap() };
        tokio::pin!(cancelled);
        let mut admission = Box::pin(prepare_spawn(cancelled.as_mut(), async {
            settled.await.unwrap();
            reaped.store(true, Ordering::SeqCst);
            if probe_fails {
                anyhow::bail!("probe failed after stop");
            }
            Ok(())
        }));
        assert!(futures_util::poll!(&mut admission).is_pending());
        stop.send(Err(anyhow::anyhow!("revoked during observation")))
            .unwrap();
        assert!(
            futures_util::poll!(&mut admission).is_pending(),
            "stop cannot abandon probe cleanup"
        );
        assert!(!reaped.load(Ordering::SeqCst));
        settle.send(()).unwrap();
        assert!(!admission.await.unwrap(), "stop wins before physical spawn");
        assert!(reaped.load(Ordering::SeqCst));
    }
}

#[tokio::test]
async fn caller_disappearance_during_preflight_also_denies_spawn() {
    let (stop, stopped) = oneshot::channel::<Result<()>>();
    let cancelled = async {
        stopped
            .await
            .unwrap_or_else(|_| Err(anyhow::anyhow!("caller disappeared")))
    };
    tokio::pin!(cancelled);
    assert!(!prepare_spawn(cancelled.as_mut(), async move {
        drop(stop);
        Ok(())
    })
    .await
    .unwrap());
}

struct RetainedLease(Arc<AtomicBool>);
impl Drop for RetainedLease {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// No process/supervisor here: exercise the real caller/owned-task join boundary
/// with a cleanup barrier and a lease-shaped Drop owner, not timing sleeps.
#[tokio::test]
async fn dropping_command_caller_retains_owned_cleanup_and_lease() {
    let lifecycle = RuntimeLifecycle::new_shared();
    let released = Arc::new(AtomicBool::new(false));
    let lease = RetainedLease(released.clone());
    let (stop, stopped) = oneshot::channel::<Result<()>>();
    let (observed_stop, stop_seen) = oneshot::channel();
    let (finish_cleanup, cleanup) = oneshot::channel();
    let task = lifecycle
        .spawn(OwnedWork::Effect, None, async move {
            let _lease = lease;
            assert!(stopped.await.is_err(), "caller drop must close stop sender");
            observed_stop.send(()).unwrap();
            cleanup.await.unwrap();
            Ok(before_spawn("state-machine-only".into(), None))
        })
        .unwrap();
    let mut caller = Box::pin(await_settlement(task, stop, std::future::pending()));
    assert!(futures_util::poll!(&mut caller).is_pending());
    drop(caller);
    tokio::time::timeout(Duration::from_secs(1), stop_seen)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(lifecycle.outstanding(), 1);
    assert!(
        !released.load(Ordering::SeqCst),
        "caller cannot release effect custody"
    );
    finish_cleanup.send(()).unwrap();
    let report = lifecycle.shutdown(Duration::from_secs(1)).await;
    assert!(report.clean(), "{report:?}");
    assert!(released.load(Ordering::SeqCst));
    assert_eq!(lifecycle.outstanding(), 0);
}

fn normal_exit(scope: &str, code: i32, stdout: String) -> CommandResult {
    let mut result = before_spawn(scope.into(), None);
    result.outcome.status = CommandStatus::Exited;
    result.outcome.exit_code = Some(code);
    result.outcome.stdout_bytes = stdout.len() as u64;
    result.stdout = stdout;
    result.detail = None;
    result
}

/// This is the join used by both the host and Podman command paths. Reap
/// an actual local process first, then make the join and cancellation both
/// ready before polling the caller. No dependency on a user-systemd manager.
#[tokio::test]
async fn ready_stop_wins_over_completed_local_process() {
    for stop_requested in [true, false] {
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(async move {
            let output = Command::new("/bin/sh")
                .args(["-c", "printf local; exit 7"])
                .output()
                .await?;
            drop(stopped);
            Ok(normal_exit(
                "local-exit",
                output.status.code().unwrap(),
                String::from_utf8(output.stdout)?,
            ))
        });
        while !task.is_finished() {
            tokio::task::yield_now().await;
        }
        let cancelled = std::future::poll_fn(|_| {
            if stop_requested {
                std::task::Poll::Ready(Ok(()))
            } else {
                std::task::Poll::Pending
            }
        });
        let report = await_settlement(task, stop, cancelled).await.unwrap();
        assert_eq!(
            report.outcome.status,
            if stop_requested {
                CommandStatus::Cancelled
            } else {
                CommandStatus::Exited
            }
        );
        assert_eq!(report.outcome.exit_code, Some(7));
        assert_eq!(report.stdout, "local");
        assert!(report.outcome.cleanup_confirmed);
    }
}

#[tokio::test]
async fn explicit_stop_is_forwarded_once_and_waits_for_owned_cleanup() {
    let lifecycle = RuntimeLifecycle::new_shared();
    let released = Arc::new(AtomicBool::new(false));
    let lease = RetainedLease(released.clone());
    let polls = AtomicUsize::new(0);
    let (stop, stopped) = oneshot::channel::<Result<()>>();
    let (observed_stop, stop_seen) = oneshot::channel();
    let (finish_cleanup, cleanup) = oneshot::channel();
    let task = lifecycle
        .spawn(OwnedWork::Effect, None, async move {
            let _lease = lease;
            assert_eq!(
                stopped.await.unwrap().unwrap_err().to_string(),
                "authority revoked"
            );
            observed_stop.send(()).unwrap();
            cleanup.await.unwrap();
            Ok(normal_exit(
                "state-machine-only",
                0,
                "partial output".into(),
            ))
        })
        .unwrap();
    let cancelled = std::future::poll_fn(|_| {
        assert_eq!(
            polls.fetch_add(1, Ordering::SeqCst),
            0,
            "completed stop must not be polled twice"
        );
        std::task::Poll::Ready(Err(anyhow::anyhow!("authority revoked")))
    });
    let mut caller = Box::pin(await_settlement(task, stop, cancelled));
    assert!(futures_util::poll!(&mut caller).is_pending());
    tokio::time::timeout(Duration::from_secs(1), stop_seen)
        .await
        .unwrap()
        .unwrap();
    assert!(!released.load(Ordering::SeqCst));
    assert_eq!(lifecycle.outstanding(), 1);
    assert!(futures_util::poll!(&mut caller).is_pending());
    finish_cleanup.send(()).unwrap();
    let result = tokio::time::timeout(Duration::from_secs(1), caller)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.outcome.status, CommandStatus::Cancelled);
    assert_eq!(result.outcome.exit_code, Some(0));
    assert_eq!(result.stdout, "partial output");
    assert!(result.outcome.cleanup_confirmed);
    assert!(released.load(Ordering::SeqCst));
    assert_eq!(lifecycle.outstanding(), 0);
    assert_eq!(polls.load(Ordering::SeqCst), 1);
}

async fn bounded_command(
    lifecycle: &Arc<RuntimeLifecycle>,
    lease: File,
    request: &RunCommand,
) -> Result<CommandResult> {
    let mut caller = Box::pin(run(lifecycle, lease, request, async {
        lifecycle.wait_for_stop().await;
        Ok(())
    }));
    match tokio::time::timeout(Duration::from_secs(10), &mut caller).await {
        Ok(result) => result,
        Err(_) => {
            // This is a failed gate, never a successful timeout fallback. Close
            // the caller to request stop, then give the owned effect its cleanup
            // grace. Leave the fixture directory in place if cleanup is unknown.
            drop(caller);
            let report = lifecycle.shutdown(Duration::from_secs(3)).await;
            panic!("protected command exceeded its fixture bound; cleanup report {report:?}; inspect retained owned scopes and fixture before restoring the supervisor");
        }
    }
}

fn fixture(name: &str) -> (PathBuf, File) {
    assert!(rustix::process::getuid().as_raw() != 0);
    assert_eq!(rustix::process::getuid(), rustix::process::geteuid());
    let root = std::env::temp_dir().join(format!(
        "kanto-command-{name}-{:032x}",
        rand::random::<u128>()
    ));
    std::fs::create_dir(&root).unwrap();
    let lease = File::open(&root).unwrap();
    lease.try_lock().unwrap();
    (root, lease)
}

#[test]
fn captured_lossy_streams_render_with_their_displayed_byte_lengths() {
    let mut result = before_spawn("fixture".into(), None);
    result.set_streams(b"before\xff\nstderr:\nafter", b"error \xfe");
    assert!(result.outcome.output_lossy);
    let rendered = result.render();
    let (_, stdout, stderr) = result.outcome.rendered_streams(&rendered).unwrap();
    assert_eq!(stdout, "before�\nstderr:\nafter");
    assert_eq!(stderr, "error �");
}

#[tokio::test]
#[ignore = "requires a non-root job with user-systemd visible INSIDE its service namespace"]
async fn supervised_nonzero_exit_retains_exact_output_and_retires_owned_task() {
    let (root, lease) = fixture("observed-exit");
    let lifecycle = RuntimeLifecycle::new_shared();
    let request = RunCommand {
        command: "printf 'stdout 界\\r\\ntail'; printf 'stderr α\\r\\ntail' >&2; exit 7".into(),
        cwd: ".".into(),
        timeout_seconds: Some(2),
        background: false,
        notify: None,
    };
    let result = bounded_command(&lifecycle, lease, &request).await.unwrap();
    assert_eq!(result.outcome.status, CommandStatus::Exited);
    assert_eq!(result.outcome.exit_code, Some(7));
    assert_eq!(result.outcome.signal, None);
    assert!(!result.ok(), "an observed nonzero exit is not success");
    assert_eq!(result.stdout, "stdout 界\r\ntail");
    assert_eq!(result.stderr, "stderr α\r\ntail");
    assert_eq!(result.outcome.stdout_bytes, result.stdout.len() as u64);
    assert_eq!(result.outcome.stderr_bytes, result.stderr.len() as u64);
    assert!(!result.outcome.output_lossy && !result.outcome.output_truncated);
    assert!(result.outcome.cleanup_confirmed);
    assert_eq!(lifecycle.outstanding(), 0);
    let next_lease = File::open(&root).unwrap();
    next_lease.try_lock().unwrap();
    drop(next_lease);
    std::fs::remove_dir(root).unwrap();
}

#[tokio::test]
#[ignore = "negative gate: deliberately supervisor-INACCESSIBLE non-root job; run separately"]
async fn inaccessible_supervisor_refuses_before_any_project_command() {
    let systemctl = system_tool("systemctl").unwrap();
    assert!(
        require_supervisor(&systemctl).await.is_err(),
        "negative gate requires an inaccessible manager, not a working supervisor"
    );
    let (root, lease) = fixture("no-supervisor");
    let lifecycle = RuntimeLifecycle::new_shared();
    let request = RunCommand {
        command: "printf unexpected > must-not-start".into(),
        cwd: ".".into(),
        timeout_seconds: Some(2),
        background: false,
        notify: None,
    };
    let result = bounded_command(&lifecycle, lease, &request).await;
    let error = match result {
        Err(error) => error,
        Ok(result) => panic!(
            "an inaccessible supervisor must reject before effects: {}",
            result.render()
        ),
    };
    assert!(
        error.to_string().contains("No command started."),
        "{error:#}"
    );
    assert!(!root.join("must-not-start").exists());
    assert_eq!(lifecycle.outstanding(), 0);
    let next_lease = File::open(&root).unwrap();
    next_lease.try_lock().unwrap();
    drop(next_lease);
    std::fs::remove_dir(root).unwrap();
}
