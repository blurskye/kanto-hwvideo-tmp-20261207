//! Real Git checkout filters run inside the existing supervised command scope.
use super::*;
use crate::{execution::command::system_tool, resources::RuntimeResources};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

struct Repo(PathBuf);
impl Repo {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "kanto-worktree-git-{:032x} with spaces",
            rand::random::<u128>()
        ));
        std::fs::create_dir(&root).unwrap();
        let repo = Self(root);
        repo.git(&["init", "--initial-branch=main"]);
        std::fs::write(repo.0.join("tracked.txt"), "checkout bytes\n").unwrap();
        std::fs::write(
            repo.0.join(".gitattributes"),
            "tracked.txt filter=kanto-fixture\n",
        )
        .unwrap();
        repo.git(&["add", "tracked.txt", ".gitattributes"]);
        repo.git(&["commit", "-m", "Checkout fixture"]);
        repo.git(&["config", "filter.kanto-fixture.clean", "cat"]);
        repo.git(&["config", "filter.kanto-fixture.required", "true"]);
        repo
    }
    fn git(&self, args: &[&str]) {
        let output = std::process::Command::new(system_tool("git").unwrap())
            .env_clear()
            .env("PATH", "/run/current-system/sw/bin:/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    fn filter(&self, script: &str) {
        let path = self.0.join("checkout-filter.sh");
        std::fs::write(&path, script).unwrap();
        self.git(&[
            "config",
            "filter.kanto-fixture.smudge",
            &format!("/bin/sh {}", quote(&path)),
        ]);
    }
    fn child_identity(&self) -> Option<(rustix::process::Pid, u64)> {
        let stat = std::fs::read_to_string(self.0.join("filter-child.stat")).ok()?;
        let pid = stat.split_once(' ')?.0.parse().ok()?;
        Some((rustix::process::Pid::from_raw(pid)?, process_stat(&stat)?.1))
    }

    fn child_running(&self) -> bool {
        self.child_identity().is_some_and(same_live_process)
    }
}

fn process_stat(stat: &str) -> Option<(&str, u64)> {
    // The command name is parenthesized and can itself contain spaces or ')'.
    let mut fields = stat.rsplit_once(") ")?.1.split_whitespace();
    let state = fields.next()?;
    let start = fields.nth(18)?.parse().ok()?;
    Some((state, start))
}

fn same_live_process((pid, start): (rustix::process::Pid, u64)) -> bool {
    std::fs::read_to_string(format!("/proc/{}/stat", pid.as_raw_pid()))
        .ok()
        .and_then(|stat| process_stat(&stat).map(|(state, tick)| (state != "Z", tick)))
        == Some((true, start))
}

impl Drop for Repo {
    fn drop(&mut self) {
        use rustix::process::{pidfd_open, pidfd_send_signal, PidfdFlags, Signal};

        // Open the process handle first, then verify the recorded start time.
        // Never signal a numeric PID or a process group that may have been reused.
        if let Some(identity) = self.child_identity() {
            if let Ok(child) = pidfd_open(identity.0, PidfdFlags::empty()) {
                if same_live_process(identity) {
                    let _ = pidfd_send_signal(&child, Signal::KILL);
                }
            }
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn quote(path: &Path) -> String {
    format!("'{}'", path.to_str().unwrap().replace('\'', "'\\''"))
}
async fn resources(repo: &Repo) -> RuntimeResources {
    let store = crate::storage::installed::DurableStore::connect("sqlite::memory:")
        .await
        .unwrap();
    store.migrate().await.unwrap();
    RuntimeResources::from_store(store, &repo.0.join("runtime")).unwrap()
}

#[test]
fn only_full_access_can_run_worktree_helpers() {
    let mut request = AdmittedRunRequest::from_intent(
        crate::runs::admission::original_authority::tests::intent(),
    );
    for scope in [
        AccessScope::ReadOnly,
        AccessScope::WorkspaceWrite,
        AccessScope::AutoReview,
    ] {
        request.access_scope = Some(scope);
        assert!(require_full_access(&request).is_err());
    }
    request.access_scope = Some(AccessScope::FullAccess);
    assert!(require_full_access(&request).is_ok());
}

#[test]
fn worktree_git_errors_retain_supervisor_and_capacity_causes() {
    let denied = anyhow::Error::new(std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        "fixture user-systemd socket denied",
    ))
    .context("Project command supervisor is unavailable");
    let error = git_error(denied);
    let output = error.to_string();
    assert!(output.contains("Project command supervisor is unavailable"));
    assert!(output.contains("fixture user-systemd socket denied"));
    assert!(!output.contains("requires a Git repository"));
    assert!(error.downcast_ref::<std::io::Error>().is_some());

    let output = git_error(anyhow::anyhow!(
        "Project command slots are busy. No new command started."
    ))
    .to_string();
    assert!(output.contains("Project command slots are busy"));
    assert!(output.contains("No new command started"));
    assert!(!output.contains("HEAD commit"));
}

#[test]
fn worktree_git_errors_preserve_cancellation_type() {
    let error = git_error(crate::runs::cancellation::RunCancelled.into());
    assert!(error
        .downcast_ref::<crate::runs::cancellation::RunCancelled>()
        .is_some());
    assert!(error.to_string().contains("Run cancelled"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires real disposable Git and non-root user-systemd command supervision"]
async fn worktree_git_preserves_legitimate_checkout_filters() {
    let repo = Repo::new();
    repo.filter(&format!(
        "printf ran > {}\ncat\n",
        quote(&repo.0.join("filter-ran"))
    ));
    let resources = resources(&repo).await;
    let context = resources.run_context();
    let directory = Directory::at(&repo.0).unwrap();
    let target = repo.0.join("filtered checkout");
    let authority: LiveAuthority = Arc::new(|| Box::pin(async { Ok(()) }));
    let lease = directory.mutation_lease().unwrap();
    git(
        &context,
        &lease,
        ".",
        &[
            "worktree",
            "add",
            "-b",
            "filtered",
            target.to_str().unwrap(),
            "HEAD",
        ],
        &authority,
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(repo.0.join("filter-ran")).unwrap(),
        "ran"
    );
    assert_eq!(
        std::fs::read_to_string(target.join("tracked.txt")).unwrap(),
        "checkout bytes\n"
    );
    assert_eq!(resources.handles.lifecycle.outstanding(), 0);
    drop(lease);
    directory.mutation_lease().unwrap();
    resources.shutdown_owned_work(Duration::from_secs(3)).await;
}

#[derive(Clone, Copy)]
enum Stop {
    Authority,
    Runtime,
    Timeout,
}

async fn hanging_filter(stop: Stop) {
    let repo = Repo::new();
    let child_script = format!(
        "IFS= read -r identity < \"/proc/$$/stat\"; printf '%s\\n' \"$identity\" > {}; while :; do sleep 1; done",
        quote(&repo.0.join("filter-child.stat")),
    );
    repo.filter(&format!(
        "{} /bin/sh -c '{}' &\nwait\n",
        quote(&system_tool("setsid").unwrap()),
        child_script.replace('\'', "'\\''"),
    ));
    let resources = resources(&repo).await;
    let context = resources.run_context();
    let directory = Directory::at(&repo.0).unwrap();
    let target = repo.0.join("hanging checkout");
    let revoked = Arc::new(AtomicBool::new(false));
    let authority: LiveAuthority = Arc::new({
        let revoked = revoked.clone();
        move || {
            let revoked = revoked.clone();
            Box::pin(async move {
                anyhow::ensure!(
                    !revoked.load(Ordering::SeqCst),
                    "worktree fixture authority revoked"
                );
                Ok(())
            })
        }
    });
    let args = [
        "worktree",
        "add",
        "-b",
        "hanging",
        target.to_str().unwrap(),
        "HEAD",
    ];
    {
        let lease = directory.mutation_lease().unwrap();
        let operation = git(&context, &lease, ".", &args, &authority);
        tokio::pin!(operation);
        let started = async {
            while repo.child_identity().is_none() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::select! {
            result = &mut operation => panic!("filter did not start: {result:?}"),
            result = tokio::time::timeout(Duration::from_secs(15), started) => result.unwrap(),
        }
        assert!(repo.child_running());
        match stop {
            Stop::Authority => {
                revoked.store(true, Ordering::SeqCst);
            }
            Stop::Runtime => resources.handles.lifecycle.request_stop(),
            Stop::Timeout => {}
        }
        // Even after the latest allowed startup, a stop must settle before Git's
        // independent command timeout, not merely return the right error afterward.
        let wait = match stop {
            Stop::Timeout => Duration::from_secs(GIT_TIMEOUT_SECONDS + 15),
            Stop::Authority | Stop::Runtime => Duration::from_secs(12),
        };
        let error = tokio::time::timeout(wait, &mut operation)
            .await
            .expect("Git and filter cleanup must settle")
            .unwrap_err();
        let detail = format!("{error:#}");
        match stop {
            Stop::Authority => {
                assert!(
                    detail.contains("worktree fixture authority revoked"),
                    "{detail}"
                );
                assert!(!detail.contains("timed_out"), "{detail}");
            }
            Stop::Runtime => {
                assert!(detail.contains("\"status\":\"cancelled\""), "{detail}");
                assert!(!detail.contains("timed_out"), "{detail}");
            }
            Stop::Timeout => assert!(detail.contains("timed_out"), "{detail}"),
        }
        assert!(
            !repo.child_running(),
            "checkout filter survived Git settlement: {error:#}"
        );
    }
    directory.mutation_lease().unwrap();
    assert_eq!(resources.handles.lifecycle.outstanding(), 0);
    resources.shutdown_owned_work(Duration::from_secs(3)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires real disposable Git and non-root user-systemd command supervision"]
async fn worktree_git_cancellation_stops_checkout_filter_tree() {
    hanging_filter(Stop::Authority).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires real disposable Git and non-root user-systemd command supervision"]
async fn worktree_git_runtime_stop_stops_checkout_filter_tree() {
    hanging_filter(Stop::Runtime).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires real disposable Git and non-root user-systemd command supervision; takes 30 seconds"]
async fn worktree_git_timeout_stops_checkout_filter_tree() {
    hanging_filter(Stop::Timeout).await;
}
