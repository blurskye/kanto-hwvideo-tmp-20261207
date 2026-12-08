//! Stops and joins owned work and reports the cleanup that was actually observed.

use super::*;

impl ShutdownReport {
    /// A clean shutdown stopped admitting work, joined every owned task and
    /// never had to abort a supervising execution, a provider stream or an
    /// effect with unconfirmed cleanup. A provider stream that had to be aborted
    /// is not clean: the attempt capture owns received evidence, the physical
    /// run-owner clone and returned credential-rotation custody inside that
    /// task, so forcing it drops uncommitted work instead of confirming it.
    /// Cooperative provider completion still counts as clean. A poisoned lock
    /// is never clean.
    pub fn clean(&self) -> bool {
        self.admission_quiesced
            && self.executions_aborted == 0
            && self.provider_tasks_aborted == 0
            && self.effects_aborted == 0
            && self.unjoined == 0
            && !self.forced_stop
            && !self.lock_poisoned
    }
}

#[derive(Default)]
struct AbortCounts {
    total: usize,
    executions: usize,
    providers: usize,
    effects: usize,
    interrupted_runs: Vec<String>,
}

impl RuntimeLifecycle {
    /// Close admission and give owned work `grace` to stop cooperatively,
    /// then abort ordinary tasks and wait briefly for them to drop. Dispatched
    /// Git merges have a separate bound; received account rotations must drain.
    /// Registrations are removed only after the owned future or blocking
    /// closure drops, so `unjoined` always names cleanup that was not confirmed,
    /// never a claimed join.
    pub async fn shutdown(&self, grace: Duration) -> ShutdownReport {
        const ABORT_JOIN_BOUND: Duration = Duration::from_secs(2);
        // Covers the Git operation, its abort and verification, and child reaping.
        const GIT_MERGE_BOUND: Duration = Duration::from_secs(26);
        let started = tokio::time::Instant::now();
        // The accounting boundary is the first stop, not this call: a caller
        // (such as the daemon) may close the gate before invoking shutdown.
        // The closed gate freezes ordinary admission. Forced PTY cleanup and
        // handoffs of received provider credentials can still register while
        // their owning tasks are retiring.
        let first_shutdown = !self.shutdown_reported.swap(true, Ordering::SeqCst);
        self.request_stop();
        let cooperatively_completed_before = if first_shutdown {
            let baseline = self.stop_completed_baseline.load(Ordering::SeqCst);
            if baseline == usize::MAX {
                // A gate that was already closed before this runtime tracked a
                // baseline still starts accounting now rather than counting
                // pre-stop completions.
                self.lock_registry().cooperatively_completed
            } else {
                baseline
            }
        } else {
            self.completed_reported.load(Ordering::SeqCst)
        };
        let deadline = tokio::time::Instant::now() + grace;
        let admission_quiesced = self.wait_admission_drained(deadline).await;
        self.wait_tasks_empty(deadline).await;

        let aborted = self.abort_registered();
        let abort_deadline = tokio::time::Instant::now() + ABORT_JOIN_BOUND;
        let mut report = ShutdownReport {
            admission_quiesced,
            forced_stop: aborted.total > 0,
            executions_aborted: aborted.executions,
            provider_tasks_aborted: aborted.providers,
            effects_aborted: aborted.effects,
            interrupted_runs: aborted.interrupted_runs,
            ..ShutdownReport::default()
        };
        // Don't abort a dispatched merge during cleanup. An owner that still
        // hasn't joined by the deadline remains visible in the report.
        self.wait_tasks_empty(abort_deadline).await;
        self.wait_git_merges(started + GIT_MERGE_BOUND).await;
        self.wait_account_rotations().await;

        report.unjoined = self.outstanding();
        let total_completed = self.lock_registry().cooperatively_completed;
        report.completed = total_completed.saturating_sub(cooperatively_completed_before);
        // Remember what this report already accounted so a repeated shutdown
        // reports only completions observed after this close, never a duplicate.
        self.completed_reported
            .store(total_completed, Ordering::SeqCst);
        // Final gate state: an accepted operation that released its slot while
        // the tasks above were being aborted is reported quiesced, and a leaked
        // slot is reported open instead of trusted from the cooperative pass.
        report.admission_quiesced = self.lock_admission().admitted == 0;
        report.lock_poisoned = self.poisoned.load(Ordering::SeqCst);
        report
    }

    async fn wait_admission_drained(&self, deadline: tokio::time::Instant) -> bool {
        loop {
            if self.lock_admission().admitted == 0 {
                return true;
            }
            tokio::select! {
                _ = self.admission_idle.notified() => {}
                _ = tokio::time::sleep_until(deadline) => return self.lock_admission().admitted == 0,
            }
        }
    }

    async fn wait_tasks_empty(&self, deadline: tokio::time::Instant) -> bool {
        loop {
            let idle = self.tasks_idle.notified();
            if self.outstanding() == 0 {
                return true;
            }
            tokio::select! {
                _ = idle => {}
                _ = tokio::time::sleep_until(deadline) => return self.outstanding() == 0,
            }
        }
    }

    async fn wait_git_merges(&self, deadline: tokio::time::Instant) {
        loop {
            let idle = self.tasks_idle.notified();
            if !self
                .lock_registry()
                .tasks
                .values()
                .any(|task| task.work == OwnedWork::GitMerge)
            {
                return;
            }
            if tokio::time::timeout_at(deadline, idle).await.is_err() {
                return;
            }
        }
    }

    async fn wait_account_rotations(&self) {
        while self
            .lock_registry()
            .tasks
            .values()
            .any(|task| task.work == OwnedWork::AccountRotation)
        {
            self.tasks_idle.notified().await;
        }
    }

    /// Deliver abort to every still-registered abortable task exactly once. Entries stay
    /// registered until the task future is dropped, so an aborted task that has
    /// not observed cancellation keeps its registration and is later reported
    /// as unjoined instead of vanishing from the registry.
    fn abort_registered(&self) -> AbortCounts {
        let mut counts = AbortCounts::default();
        let mut registry = self.lock_registry();
        for task in registry.tasks.values_mut() {
            if task.work == OwnedWork::GitMerge || task.aborted {
                continue;
            }
            match task.work {
                OwnedWork::Execution => counts.executions += 1,
                OwnedWork::ProviderStream | OwnedWork::RealtimeSession => counts.providers += 1,
                OwnedWork::Effect => counts.effects += 1,
                OwnedWork::GitMerge => unreachable!("Git merge tasks are not aborted"),
                OwnedWork::AccountRotation => continue,
            }
            task.aborted = true;
            counts.total += 1;
            if task.work == OwnedWork::Execution {
                if let Some(run_id) = task.run_id.as_ref() {
                    counts.interrupted_runs.push(run_id.clone());
                }
            }
            task.abort.abort();
        }
        counts
    }
}

impl RuntimeResources {
    /// Bounded owned shutdown for this runtime instance. Daemon composition
    /// calls this before releasing the installation lock.
    pub async fn shutdown_owned_work(&self, grace: Duration) -> ShutdownReport {
        self.handles.lifecycle.request_stop();
        let deadline = tokio::time::Instant::now() + grace;
        let mcp_stopped = tokio::time::timeout_at(deadline, self.handles.mcp_stdio.shutdown())
            .await
            .is_ok();
        let mut report = self
            .handles
            .lifecycle
            .shutdown(deadline.saturating_duration_since(tokio::time::Instant::now()))
            .await;
        if !mcp_stopped {
            report.unjoined += 1;
        }
        report
    }
}
