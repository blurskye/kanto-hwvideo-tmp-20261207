use super::*;
use crate::execution::command::{capture_output, deliver_stdin, CaptureError, CapturedOutput};
use std::sync::atomic::{AtomicBool, Ordering};

/// The place a host command runs in. Typed hooks and the host engine ignore it.
fn project_place() -> Place {
    Place {
        granted_roots: vec![PathBuf::from("/project")],
        cwd: PathBuf::from("/project"),
    }
}
fn invocation(input: Vec<u8>) -> Result<TypedInvocation> {
    TypedInvocation::new(
        PathBuf::from("/usr/bin/configured-check"),
        vec![],
        ".".into(),
        input,
        30,
    )
}
#[test]
fn literal_argv_has_no_implicit_shell_and_diagnostic_debug_is_redacted() {
    let argv = vec![
        "".into(),
        "$(touch forbidden); > file".into(),
        "${SERVICE_TOKEN}".into(),
        "single' double\"\\\n界🦀\r\n".into(),
        "--unit=other.scope".into(),
    ];
    let input = b" {\"event\":\"check\"} \r\n".to_vec();
    let request = TypedInvocation::new(
        PathBuf::from("/usr/bin/check"),
        argv.clone(),
        ".".into(),
        input.clone(),
        30,
    )
    .unwrap();
    assert_eq!(format!("{request:?}"), "TypedInvocation([REDACTED])");
    let request = Invocation::Typed(request);
    let mut command = Command::new("not-executed-systemd-run");
    command.arg("--");
    request
        .apply_arguments(&mut command, &project_place())
        .unwrap();
    let observed: Vec<_> = command
        .as_std()
        .get_args()
        .map(|arg| arg.to_str().unwrap())
        .collect();
    let mut expected = vec!["--", "/usr/bin/check"];
    expected.extend(argv.iter().map(String::as_str));
    assert_eq!(observed, expected);
    let Input::Bytes(actual) = request.into_input() else {
        panic!("typed stdin required")
    };
    assert_eq!(actual, input);
}
#[test]
fn legacy_shell_contract_stays_literal_shell_text_with_null_input() {
    let shell = "printf '$VALUE'; printf '界\\r\\n'";
    let request = Invocation::Shell(
        RunCommand {
            command: shell.into(),
            cwd: ".".into(),
            timeout_seconds: Some(1200),
            background: false,
            notify: None,
        },
        None,
        crate::execution::engine::host(),
    );
    assert_eq!(request.timeout_seconds(), 1200);
    let mut command = Command::new("not-executed-systemd-run");
    request
        .apply_arguments(&mut command, &project_place())
        .unwrap();
    assert_eq!(
        command
            .as_std()
            .get_args()
            .map(|arg| arg.to_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["/bin/sh", "-c", shell]
    );
    assert!(matches!(request.into_input(), Input::Closed));
}
#[test]
fn json_stdin_bounds_count_bytes_not_characters_and_preserve_exact_encoding() {
    let exact = " \r\n{\"text\":\"界🦀\\r\\nnext\\n\"}\r\n "
        .as_bytes()
        .to_vec();
    assert_eq!(invocation(exact.clone()).unwrap().stdin_json, exact);
    let mut maximum = exact.clone();
    maximum.resize(STDIN_LIMIT, b' ');
    assert_eq!(invocation(maximum.clone()).unwrap().stdin_json, maximum);
    maximum.push(b' ');
    assert!(invocation(maximum).is_err());
    assert!(invocation(vec![]).is_err());
    for bad in [
        b"[]".as_slice(),
        b"null",
        b"{\"sensitive-token\":bad}",
        b"{\"text\":\"\xff\"}",
    ] {
        let error = invocation(bad.to_vec()).unwrap_err().to_string();
        assert!(!error.contains("sensitive-token"));
    }
}
#[test]
fn rejects_path_argv_cwd_and_timeout_errors_without_echoing_values() {
    for path in ["", "check", "/", "/bin/../check", "/bin/secret\0token"] {
        assert!(
            TypedInvocation::new(PathBuf::from(path), vec![], ".".into(), b"{}".to_vec(), 30)
                .is_err()
        );
    }
    for args in [
        vec!["secret\0token".into()],
        vec!["x".repeat(16385)],
        vec!["".into(); ARGUMENT_COUNT_LIMIT + 1],
        vec!["x".repeat(16384); 5],
    ] {
        let error = TypedInvocation::new(
            PathBuf::from("/bin/check"),
            args,
            ".".into(),
            b"{}".to_vec(),
            30,
        )
        .unwrap_err()
        .to_string();
        assert!(!error.contains("secret"));
    }
    for cwd in ["", "../escape", "/absolute", "nul\0value"] {
        assert!(TypedInvocation::new(
            PathBuf::from("/bin/check"),
            vec![],
            cwd.into(),
            b"{}".to_vec(),
            30
        )
        .is_err());
    }
    for timeout in [0, 301, u64::MAX] {
        assert!(TypedInvocation::new(
            PathBuf::from("/bin/check"),
            vec![],
            ".".into(),
            b"{}".to_vec(),
            timeout
        )
        .is_err());
    }
}
#[tokio::test]
async fn stdin_delivery_preserves_unicode_crlf_and_eof_under_backpressure() {
    let (write, mut read) = tokio::io::duplex(7);
    let bytes = " {\"text\":\"α界🦀\\r\\n\\n\"}\r\n".as_bytes().to_vec();
    let (delivered, received) =
        tokio::join!(deliver_stdin(Some(write), Some(bytes.clone())), async {
            let mut received = Vec::new();
            read.read_to_end(&mut received).await.unwrap();
            received
        });
    assert!(delivered.is_ok());
    assert_eq!(received, bytes);
}
#[tokio::test]
async fn missing_or_broken_stdin_is_failure_not_an_exit_success_or_retry() {
    assert!(deliver_stdin(None::<tokio::io::DuplexStream>, None)
        .await
        .is_ok());
    assert!(matches!(
        deliver_stdin(None::<tokio::io::DuplexStream>, Some(b"{}".to_vec())).await,
        Err(CaptureError::Input)
    ));
    let (write, read) = tokio::io::duplex(1);
    drop(read);
    assert!(matches!(
        deliver_stdin(Some(write), Some(b"{}".to_vec())).await,
        Err(CaptureError::Input)
    ));
}
#[tokio::test]
async fn secret_bound_output_is_discarded_even_when_encoded_and_still_bounded() {
    // Exact-value redaction cannot remove arbitrary transformations of secrets.
    let bytes = b"secret-token\nencoded=c2VjcmV0LXRva2Vu\nreversed=nekot-terces\n";
    let mut out = CapturedOutput::new(false);
    assert!(capture_output(bytes.as_slice(), &mut out).await.is_ok());
    assert!(out.bytes.is_empty());
    assert_eq!(out.total, bytes.len() as u64);
    let mut out = CapturedOutput::new(false);
    assert!(matches!(
        capture_output(vec![b'x'; OUTPUT_LIMIT + 1].as_slice(), &mut out).await,
        Err(CaptureError::Limit)
    ));
    assert!(out.bytes.is_empty());
    assert_eq!(out.total, OUTPUT_LIMIT as u64);
}
#[test]
fn supervisor_and_interpreter_control_environment_cannot_be_secret_slots() {
    assert!(valid_command_environment_slot("SERVICE_TOKEN"));
    for name in [
        "PATH",
        "HOME",
        "LD_PRELOAD",
        "DYLD_INSERT_LIBRARIES",
        "BASH_ENV",
        "GIT_SSH_COMMAND",
        "SYSTEMD_UNIT_PATH",
        "DBUS_SESSION_BUS_ADDRESS",
        "XDG_RUNTIME_DIR",
        "NOTIFY_SOCKET",
        "LISTEN_FDS",
        "GCONV_PATH",
        "PYTHONSTARTUP",
        "RUBYLIB",
        "LC_ALL",
        "TMPDIR",
    ] {
        assert!(!valid_command_environment_slot(name), "{name}");
        let environment = SecretEnvironment::for_tests(&[(name, "sensitive-token")]);
        let error = validate_environment(&environment).unwrap_err().to_string();
        assert!(!error.contains("sensitive-token"));
    }
    let environment = SecretEnvironment::for_tests(&[("SERVICE_TOKEN", "sensitive\0token")]);
    assert!(validate_environment(&environment).is_err());
    let value = "x".repeat(ENVIRONMENT_BYTES_LIMIT);
    let environment = SecretEnvironment::for_tests(&[("SERVICE_TOKEN", &value)]);
    assert!(validate_environment(&environment).is_err());
}
fn fixture(name: &str) -> (PathBuf, File) {
    let root = std::env::temp_dir().join(format!(
        "kanto-typed-{name}-{:032x}",
        rand::random::<u128>()
    ));
    std::fs::create_dir(&root).unwrap();
    let lease = File::open(&root).unwrap();
    lease.try_lock().unwrap();
    (root, lease)
}
#[test]
fn captured_lease_rejects_replaced_root_cwd_symlink_and_moved_identity() {
    let (root, lease) = fixture("lease");
    std::fs::create_dir(root.join("inside")).unwrap();
    let captured = LeaseDirectory::capture(&lease, "inside").unwrap();
    captured.revalidate(&lease, "inside").unwrap();
    std::fs::rename(root.join("inside"), root.join("old")).unwrap();
    std::fs::create_dir(root.join("inside")).unwrap();
    assert!(captured.revalidate(&lease, "inside").is_err());
    std::fs::remove_dir(root.join("inside")).unwrap();
    std::os::unix::fs::symlink(root.join("old"), root.join("inside")).unwrap();
    assert!(LeaseDirectory::capture(&lease, "inside").is_err());
    let moved = root.with_extension("moved");
    std::fs::rename(&root, &moved).unwrap();
    std::fs::create_dir(&root).unwrap();
    assert!(captured.revalidate(&lease, "inside").is_err());
    drop(captured);
    drop(lease);
    std::fs::remove_dir(root).unwrap();
    std::fs::remove_dir_all(moved).unwrap();
}
#[tokio::test]
async fn typed_cancel_before_spawn_never_polls_authority_or_registers_effect() {
    if rustix::process::getuid().as_raw() == 0
        || rustix::process::getuid() != rustix::process::geteuid()
    {
        eprintln!("UNVERIFIED non-root typed cancellation gate: not run for root/setuid");
        return;
    }
    let (root, lease) = fixture("already-stopped");
    let lifecycle = RuntimeLifecycle::new_shared();
    let polled = Arc::new(AtomicBool::new(false));
    let authority = {
        let polled = polled.clone();
        async move {
            polled.store(true, Ordering::SeqCst);
            anyhow::bail!("cancelled intent cannot resolve credentials")
        }
    };
    let result = run_typed(
        &lifecycle,
        lease,
        invocation(b"{}".to_vec()).unwrap(),
        authority,
        None,
        std::future::ready(Err(anyhow::anyhow!("revoked"))),
    )
    .await
    .unwrap();
    assert_eq!(result.outcome.status, CommandStatus::Cancelled);
    assert!(result.outcome.cleanup_confirmed);
    assert_eq!(lifecycle.outstanding(), 0);
    assert!(!polled.load(Ordering::SeqCst));
    std::fs::remove_dir(root).unwrap();
}

#[tokio::test]
async fn forced_shutdown_cannot_release_begun_physical_cleanup_lease_or_capacity() {
    // Exercise the EXACT lifecycle registration used by start_owned, without
    // spawning a command or manipulating any supervisor/service configuration.
    let (root, lease) = fixture("unknown-cleanup-custody");
    let lifecycle = RuntimeLifecycle::new_shared();
    let capacity = Arc::new(tokio::sync::Semaphore::new(1));
    let permit = capacity.clone().acquire_owned().await.unwrap();
    let (started, begun) = tokio::sync::oneshot::channel();
    let (finish, cleanup) = tokio::sync::oneshot::channel();
    let executor = tokio::runtime::Handle::current();
    let job = lifecycle
        .spawn_blocking_effect(None, move || {
            let _lease = lease;
            let _slot = permit;
            started.send(()).unwrap();
            executor.block_on(cleanup).unwrap();
        })
        .unwrap();
    begun.await.unwrap(); // after physical closure began, never a queued guess
    let report = lifecycle.shutdown(Duration::ZERO).await;
    assert!(!report.clean());
    assert_eq!(report.unjoined, 1, "abort request is not observed cleanup");
    assert_eq!(lifecycle.outstanding(), 1);
    let fresh = File::open(&root).unwrap();
    assert!(
        matches!(fresh.try_lock(), Err(std::fs::TryLockError::WouldBlock)),
        "forced shutdown released the lease while physical cleanup was held"
    );
    assert!(capacity.try_acquire().is_err());
    finish.send(()).unwrap();
    job.await.unwrap();
    assert_eq!(lifecycle.outstanding(), 0);
    assert!(capacity.try_acquire().is_ok());
    // On Linux, a subprocess forked by another test can briefly retain the
    // same flock after the owner closes its fd, until exec handles CLOEXEC.
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match fresh.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) => {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(error) => panic!("could not check lease release: {error:?}"),
            }
        }
    })
    .await
    .expect("the project lease stayed locked after physical cleanup joined");
    drop(fresh);
    std::fs::remove_dir(root).unwrap();
}

// The probes below spawn real processes under the non-root user-systemd supervisor, so they
// are ignored by default and must be run explicitly on a host that provides one.
async fn bounded_typed(
    owner: &Arc<RuntimeLifecycle>,
    lease: File,
    invocation: TypedInvocation,
    authorize: impl Future<Output = Result<Option<SecretEnvironment>>> + Send + 'static,
    cancelled: impl Future<Output = Result<()>>,
) -> Result<CommandResult> {
    let mut caller = Box::pin(run_typed(
        owner, lease, invocation, authorize, None, cancelled,
    ));
    match tokio::time::timeout(Duration::from_secs(15), &mut caller).await {
        Ok(result) => result,
        Err(_) => {
            drop(caller);
            let report = owner.shutdown(Duration::from_secs(3)).await;
            panic!(
                "typed fixture exceeded its bound; not success; retain fixture and inspect actual scopes/cleanup: {report:?}"
            );
        }
    }
}
fn python(script: &str, argv: Vec<String>, input: Vec<u8>, timeout: u64) -> TypedInvocation {
    let mut arguments = vec!["-c".into(), script.into()];
    arguments.extend(argv);
    TypedInvocation::new(
        super::super::system_tool("python3").expect("VPS fixture requires installed python3"),
        arguments,
        ".".into(),
        input,
        timeout,
    )
    .unwrap()
}
fn nonroot() {
    assert_ne!(rustix::process::getuid().as_raw(), 0);
    assert_eq!(rustix::process::getuid(), rustix::process::geteuid());
}
fn ordinary_authority() -> impl Future<Output = Result<Option<SecretEnvironment>>> + Send {
    std::future::ready(Ok(None))
}
fn pending_stop() -> impl Future<Output = Result<()>> {
    std::future::pending()
}
fn release_fixture(root: PathBuf, lifecycle: &Arc<RuntimeLifecycle>, result: &CommandResult) {
    assert!(result.outcome.cleanup_confirmed);
    assert_eq!(lifecycle.outstanding(), 0);
    let fresh = File::open(&root).unwrap();
    fresh.try_lock().unwrap();
    drop(fresh);
    std::fs::remove_dir_all(root).unwrap();
}
#[tokio::test]
#[ignore = "requires non-root user-systemd: typed argv/stdin/exit probe"]
async fn typed_exec_observes_literal_argv_exact_stdin_and_nonzero_exit() {
    nonroot();
    let (root, lease) = fixture("argv-input");
    let lifecycle = RuntimeLifecycle::new_shared();
    let argv = vec![
        "$(touch must-not-exist)".into(),
        "${HOME}".into(),
        "line\r\n界🦀".into(),
        "--flag=quote'\";".into(),
    ];
    let input = " {\"event\":\"α界🦀\\r\\n\\n\"} \r\n".as_bytes().to_vec();
    let script = "import sys,json; sys.stdout.buffer.write(sys.stdin.buffer.read()); sys.stderr.write(json.dumps(sys.argv[1:],ensure_ascii=True)); sys.exit(7)";
    let result = bounded_typed(
        &lifecycle,
        lease,
        python(script, argv.clone(), input.clone(), 3),
        ordinary_authority(),
        pending_stop(),
    )
    .await
    .unwrap();
    assert_eq!(result.outcome.status, CommandStatus::Exited);
    assert_eq!(result.outcome.exit_code, Some(7));
    assert!(!result.ok());
    assert_eq!(result.stdout.as_bytes(), input);
    assert_eq!(
        serde_json::from_str::<Vec<String>>(&result.stderr).unwrap(),
        argv
    );
    assert!(!root.join("must-not-exist").exists());
    release_fixture(root, &lifecycle, &result);
}
#[tokio::test]
#[ignore = "requires non-root user-systemd: current authority gate after supervisor preflight"]
async fn fresh_authority_denial_and_revision_conflict_never_start_typed_effect() {
    nonroot();
    for reason in [
        "grants revoked",
        "captured hook revision changed",
        "A-B-A resource epoch changed",
        "budget expired",
    ] {
        let (root, lease) = fixture("denied");
        let lifecycle = RuntimeLifecycle::new_shared();
        let request = python(
            "open('must-not-exist','w').write('bad')",
            vec![],
            b"{}".to_vec(),
            3,
        );
        let result = bounded_typed(
            &lifecycle,
            lease,
            request,
            async move { anyhow::bail!(reason) },
            pending_stop(),
        )
        .await;
        assert!(result.is_err());
        assert!(!root.join("must-not-exist").exists());
        assert_eq!(lifecycle.outstanding(), 0);
        let fresh = File::open(&root).unwrap();
        fresh.try_lock().unwrap();
        drop(fresh);
        std::fs::remove_dir(root).unwrap();
    }
}
#[tokio::test]
#[ignore = "requires non-root user-systemd: lease race during deferred authority"]
async fn replaced_cwd_after_preflight_denies_spawn_instead_of_using_new_directory() {
    nonroot();
    let (root, lease) = fixture("cwd-race");
    std::fs::create_dir(root.join("inside")).unwrap();
    let lifecycle = RuntimeLifecycle::new_shared();
    let mut request = python(
        "open('must-not-exist','w').write('bad')",
        vec![],
        b"{}".to_vec(),
        3,
    );
    request.cwd = "inside".into();
    let mutate = root.clone();
    let result = bounded_typed(
        &lifecycle,
        lease,
        request,
        async move {
            std::fs::rename(mutate.join("inside"), mutate.join("old"))?;
            std::fs::create_dir(mutate.join("inside"))?;
            Ok(None)
        },
        pending_stop(),
    )
    .await;
    assert!(result.is_err());
    assert!(!root.join("inside/must-not-exist").exists());
    assert_eq!(lifecycle.outstanding(), 0);
    std::fs::remove_dir_all(root).unwrap();
}
#[tokio::test]
#[ignore = "requires non-root user-systemd: lifecycle stop with no caller cancellation monitor"]
async fn runtime_stop_itself_cancels_typed_tree_even_when_caller_stop_never_resolves() {
    nonroot();
    let (root, lease) = fixture("runtime-stop");
    let lifecycle = RuntimeLifecycle::new_shared();
    let caller = tokio::spawn({
        let lifecycle = lifecycle.clone();
        async move {
            bounded_typed(
                &lifecycle,
                lease,
                python(TREE, vec![], large_input(), 10),
                ordinary_authority(),
                pending_stop(),
            )
            .await
        }
    });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !root.join("pids").exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "typed fixture did not start"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    lifecycle.request_stop();
    let report = lifecycle.shutdown(Duration::from_secs(10)).await;
    assert!(
        report.clean(),
        "cooperative physical cleanup must be joined: {report:?}"
    );
    let result = caller.await.unwrap().unwrap();
    assert_eq!(result.outcome.status, CommandStatus::Cancelled);
    tree_is_gone(&root).await;
    release_fixture(root, &lifecycle, &result);
}
fn large_input() -> Vec<u8> {
    let mut bytes = b"{}".to_vec();
    bytes.resize(STDIN_LIMIT, b' ');
    bytes
}
// Child is in the SAME inherited scope, deliberately keeps output open and
// never reads stdin. The marker records owned fixture identities for inspection,
// not a PID control interface. No unrelated process is signalled by tests.
const TREE: &str = "import os,time\npid=os.fork()\nif pid==0:\n time.sleep(30)\n os._exit(0)\nopen('pids','w').write(str(os.getpid())+' '+str(pid))\ntime.sleep(30)\n";
async fn tree_is_gone(root: &Path) {
    let pids = std::fs::read_to_string(root.join("pids")).unwrap();
    let deadline = tokio::time::Instant::now() + CLEANUP_TIMEOUT;
    loop {
        if pids
            .split_whitespace()
            .all(|pid| !PathBuf::from(format!("/proc/{pid}")).exists())
        {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "owned fixture tree was not reaped after claimed cleanup"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
#[tokio::test]
#[ignore = "requires non-root user-systemd: scope/tree cancellation during bounded stdin"]
async fn cancel_during_stdin_joins_actual_tree_before_releasing_lease() {
    nonroot();
    let (root, lease) = fixture("cancel-input");
    let lifecycle = RuntimeLifecycle::new_shared();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let caller = tokio::spawn({
        let lifecycle = lifecycle.clone();
        async move {
            bounded_typed(
                &lifecycle,
                lease,
                python(TREE, vec![], large_input(), 10),
                ordinary_authority(),
                async {
                    stopped.await.context("fixture stop sender lost")?;
                    Ok(())
                },
            )
            .await
        }
    });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !root.join("pids").exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "typed fixture never started; retain fixture and inspect supervisor"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        File::open(&root).unwrap().try_lock().is_err(),
        "owned effect must still hold lease"
    );
    stop.send(()).unwrap();
    let result = caller.await.unwrap().unwrap();
    assert_eq!(result.outcome.status, CommandStatus::Cancelled);
    tree_is_gone(&root).await;
    release_fixture(root, &lifecycle, &result);
}
#[tokio::test]
#[ignore = "requires non-root user-systemd: stdin timeout and detached descendant cleanup"]
async fn typed_stdin_timeout_reaps_tree_and_keeps_prior_effect_fact() {
    nonroot();
    let (root, lease) = fixture("timeout-input");
    let lifecycle = RuntimeLifecycle::new_shared();
    let result = bounded_typed(
        &lifecycle,
        lease,
        python(TREE, vec![], large_input(), 1),
        ordinary_authority(),
        pending_stop(),
    )
    .await
    .unwrap();
    assert_eq!(result.outcome.status, CommandStatus::TimedOut);
    assert!(
        root.join("pids").exists(),
        "the prior file effect remains applied"
    );
    tree_is_gone(&root).await;
    release_fixture(root, &lifecycle, &result);
}
#[tokio::test]
#[ignore = "requires non-root user-systemd: broken pipe with surviving owned descendant"]
async fn broken_stdin_is_failed_even_if_parent_exit_zero_and_descendant_is_reaped() {
    nonroot();
    let (root, lease) = fixture("broken-input");
    let lifecycle = RuntimeLifecycle::new_shared();
    let script = "import os,time\npid=os.fork()\nif pid==0:\n os.close(0)\n time.sleep(30)\n os._exit(0)\nopen('pids','w').write(str(os.getpid())+' '+str(pid))\nos.close(0)\nos._exit(0)\n";
    let result = bounded_typed(
        &lifecycle,
        lease,
        python(script, vec![], large_input(), 3),
        ordinary_authority(),
        pending_stop(),
    )
    .await
    .unwrap();
    assert_eq!(result.outcome.status, CommandStatus::Failed);
    assert!(!result.ok());
    assert!(result
        .detail
        .as_deref()
        .unwrap()
        .contains("stdin delivery failed"));
    tree_is_gone(&root).await;
    release_fixture(root, &lifecycle, &result);
}

mod custody;

#[test]
fn shell_secret_values_reach_only_their_own_environment_slot() {
    let environment = crate::credentials::named::SecretEnvironment::for_tests(&[(
        "GITHUB_TOKEN",
        "ghp_example_token_value",
    )]);
    let mut command = tokio::process::Command::new("/bin/true");
    let invocation = Invocation::Shell(
        RunCommand {
            command: "printf done".into(),
            cwd: ".".into(),
            timeout_seconds: None,
            background: false,
            notify: None,
        },
        None,
        engine::host(),
    );
    let place = Place {
        granted_roots: vec!["/tmp".into()],
        cwd: "/tmp".into(),
    };
    invocation
        .apply_local_arguments(&mut command, &place, Some(&environment))
        .unwrap();
    let set = command.as_std().get_envs().any(|(name, value)| {
        name.to_str() == Some("GITHUB_TOKEN")
            && value.and_then(|value| value.to_str()) == Some("ghp_example_token_value")
    });
    assert!(set);
}

#[test]
fn shell_command_text_cannot_carry_a_resolved_value() {
    let environment = crate::credentials::named::SecretEnvironment::for_tests(&[(
        "GITHUB_TOKEN",
        "ghp_example_token_value",
    )]);
    let shell = |command: &str| {
        super::Invocation::Shell(
            kanto_contracts::tools::project::RunCommand {
                command: command.into(),
                cwd: ".".into(),
                timeout_seconds: None,
                background: false,
                notify: None,
            },
            None,
            crate::execution::engine::host(),
        )
    };
    assert!(shell("printf done")
        .reject_resolved_secrets(&environment)
        .is_ok());
    assert!(shell("echo ghp_example_token_value")
        .reject_resolved_secrets(&environment)
        .is_err());
}

fn shell_under(engine: std::sync::Arc<dyn Engine>, text: &str) -> Invocation {
    Invocation::Shell(
        kanto_contracts::tools::project::RunCommand {
            command: text.into(),
            cwd: ".".into(),
            timeout_seconds: None,
            background: false,
            notify: None,
        },
        None,
        engine,
    )
}

#[test]
fn an_engine_that_cannot_receive_secrets_refuses_them_and_adds_no_arguments() {
    let engine = crate::execution::engine::for_engine(
        &kanto_contracts::bots::EngineConfig::VirtualMachine {},
        Some("bot_1"),
        std::path::Path::new("/data"),
    )
    .unwrap();
    let place = Place {
        granted_roots: vec!["/srv/project".into()],
        cwd: "/srv/project".into(),
    };
    let environment = SecretEnvironment::for_tests(&[("API_TOKEN", "hunter2-very-secret")]);
    let mut command = Command::new("not-executed");
    let error = shell_under(engine, "true")
        .apply_local_arguments(&mut command, &place, Some(&environment))
        .unwrap_err();
    assert_eq!(error.to_string(), SECRETS_REFUSED);
    assert_eq!(command.as_std().get_args().count(), 0);
}

#[tokio::test]
async fn saved_secrets_reach_a_sandboxed_shell_through_the_real_launch_path() {
    let bwrap = [
        "/usr/bin/bwrap",
        "/bin/bwrap",
        "/run/current-system/sw/bin/bwrap",
    ]
    .into_iter()
    .find(|path| std::path::Path::new(path).is_file());
    let Some(_) = bwrap else {
        eprintln!("SKIPPED sandbox secret launch check: bubblewrap is not installed");
        return;
    };
    let base = std::env::temp_dir().join(format!(
        "kanto-secret-launch-{}",
        uuid::Uuid::new_v4().simple()
    ));
    let project = base.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let engine = crate::execution::engine::for_engine(
        &kanto_contracts::bots::EngineConfig::Sandbox { network: false },
        Some("bot_1"),
        &base,
    )
    .unwrap();
    let place = Place {
        granted_roots: vec![project.clone()],
        cwd: project,
    };
    let value = "hunter2-very-secret";
    let environment = SecretEnvironment::for_tests(&[("API_TOKEN", value)]);
    // `env` stands in for the systemd-run supervisor: it execs the sandbox argv.
    let mut command = Command::new("/usr/bin/env");
    let _file = shell_under(engine, "printf %s \"$API_TOKEN\"")
        .apply_local_arguments(&mut command, &place, Some(&environment))
        .unwrap();
    let argv: Vec<String> = command
        .as_std()
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    assert!(argv.iter().all(|arg| !arg.contains(value)));
    assert!(command
        .as_std()
        .get_envs()
        .all(|(name, _)| name != "API_TOKEN"));
    let output = command.output().await.unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), value);
    std::fs::remove_dir_all(&base).unwrap();
}
