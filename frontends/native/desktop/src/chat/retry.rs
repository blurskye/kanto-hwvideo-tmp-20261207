//! A retry owns its admission receipt; it never edits or submits the composer's draft.
use super::*;

use kanto_contracts::runs::submissions::{RetryOutcome, RetryRequest};

const FAILURE: &str = "Couldn't retry";

#[derive(Default)]
pub(super) struct RetryTurn {
    request: Option<RetryRequest>,
    pending: bool,
    observe_first: bool,
}

pub(crate) fn request(runtime_id: String, chat_id: i64, source_run_id: String) -> RetryRequest {
    RetryRequest {
        runtime_id,
        chat_id,
        source_run_id,
        operation_id: format!(
            "retry-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ),
    }
}

fn retry_source(live: Option<&str>, saved: Option<&TranscriptEntry>) -> Option<String> {
    match saved {
        Some(entry) => entry
            .failed_run
            .as_ref()
            .filter(|notice| notice.retry_allowed)
            .map(|notice| notice.run_id.clone()),
        None => live.map(str::to_owned),
    }
}

impl ChatView {
    pub(super) fn find_retry(
        &mut self,
        live_failed_run: Option<&str>,
        saved: Option<&TranscriptEntry>,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.chat_id else { return };
        if !matches!(self.rows.last(), Some(Row::Failed(_))) || self.retry_turn.request.is_some() {
            return;
        }
        let Some(source) = retry_source(live_failed_run, saved) else {
            return;
        };
        let epoch = self.epoch;
        let connection = self.session.connection.clone();
        let request = request(self.session.runtime_id.clone(), chat, source);
        let query = request.clone();
        let job = net::spawn(cx, async move { connection.retry_status(&query).await });
        self.tasks.retry_read = Some(cx.spawn(async move |this, cx| {
            let outcome = job.await;
            this.update(cx, |view, cx| {
                if view.epoch == epoch
                    && view.run.is_none()
                    && view.retry_turn.request.is_none()
                    && matches!(view.rows.last(), Some(Row::Failed(_)))
                {
                    match outcome {
                        Ok(RetryOutcome::NotObserved) => view.retry_turn.request = Some(request),
                        Err(error) if !error.definitely_rejected() => {
                            view.retry_turn.request = Some(request);
                            view.retry_turn.observe_first = true;
                        }
                        _ => return,
                    }
                    let index = view.rows.len() - 1;
                    view.list.splice(index..index + 1, 1);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    pub(super) fn retry_button(&self, index: usize) -> Option<bool> {
        (self.retry_turn.request.is_some()
            && self.run.is_none()
            && !self.loading
            && self.rows.len() == index + 1
            && matches!(self.rows.get(index), Some(Row::Failed(_))))
        .then(|| self.sending() || self.project_changing())
    }

    pub(super) fn retry_failed_turn(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.retry_button(index) != Some(false) {
            return;
        }
        let Some(request) = self.retry_turn.request.clone() else {
            return;
        };
        let observe_first = self.retry_turn.observe_first;
        self.retry_turn.pending = true;
        self.sync_composer(cx);
        self.list.splice(index..index + 1, 1);
        cx.notify();
        let connection = self.session.connection.clone();
        let epoch = self.epoch;
        let job = net::spawn(cx, async move {
            if observe_first {
                match connection.retry_status(&request).await? {
                    RetryOutcome::NotObserved => {}
                    outcome => return Ok(outcome),
                }
            }
            connection.retry_run(&request).await
        });
        self.tasks.retry_send = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |view, cx| view.finish_retry(epoch, index, result, cx))
                .ok();
        }));
    }

    pub(super) fn finish_retry(
        &mut self,
        epoch: u64,
        index: usize,
        result: Result<RetryOutcome, ClientError>,
        cx: &mut Context<Self>,
    ) {
        if epoch != self.epoch || !self.retry_turn.pending {
            return;
        }
        self.retry_turn.pending = false;
        match result {
            Ok(RetryOutcome::Accepted(receipt)) => {
                self.retry_turn = RetryTurn::default();
                self.follow_fresh_run(receipt.run.run_id, cx);
            }
            Ok(RetryOutcome::Ineligible | RetryOutcome::Conflict) => {
                // A definitive refusal admitted nothing. Keep the failed row and its
                // action in place, but give the next deliberate click a fresh operation.
                if let Some(previous) = self.retry_turn.request.take() {
                    self.retry_turn.request = Some(request(
                        previous.runtime_id,
                        previous.chat_id,
                        previous.source_run_id,
                    ));
                }
                self.retry_turn.observe_first = false;
                crate::toast::show(FAILURE, cx);
            }
            result => {
                self.retry_turn.observe_first = self.retry_turn.observe_first
                    || result.is_err_and(|error| !error.definitely_rejected());
                crate::toast::show(FAILURE, cx);
            }
        }
        self.list.splice(index..index + 1, 1);
        self.reconcile_if_pending(cx);
        self.sync_composer(cx);
        cx.notify();
    }

    /// The failed run the newest Retry would answer, once it is known to be retryable.
    pub(super) fn retry_source_run(&self) -> Option<&str> {
        self.retry_turn
            .request
            .as_ref()
            .map(|request| request.source_run_id.as_str())
    }

    pub(super) fn retry_pending(&self) -> bool {
        self.retry_turn.pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::runs::{submissions::RetryReceipt, StartedAgentRun};

    #[test]
    fn saved_failure_must_allow_retry() {
        use kanto_contracts::conversations::transcript::FailedRunNotice;
        let mut entry = super::super::tests::opening_entry(7);
        entry.message.role = "error".into();
        entry.failed_run = Some(FailedRunNotice {
            run_id: "saved-run".into(),
            retry_allowed: true,
            reason: "Couldn't finish.".into(),
        });
        assert_eq!(
            retry_source(None, Some(&entry)).as_deref(),
            Some("saved-run")
        );
        entry.failed_run.as_mut().unwrap().retry_allowed = false;
        assert_eq!(retry_source(Some("saved-run"), Some(&entry)), None);
    }

    #[gpui::test]
    fn retry_is_only_on_the_failed_tail_and_is_disabled_until_the_receipt(
        cx: &mut gpui::TestAppContext,
    ) {
        assert_eq!(retry_source(None, None), None);
        assert_eq!(
            retry_source(Some("failed-run"), None).as_deref(),
            Some("failed-run")
        );
        static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
            std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
        cx.update(|cx| cx.set_global(crate::net::Runtime(RUNTIME.handle().clone())));
        super::super::tests::toasts(cx);
        let view = cx.new(|cx| ChatView::new(super::super::tests::session(), cx));
        view.update(cx, |view, cx| {
            let original = request("runtime".into(), 9, "failed-run".into());
            view.chat_id = Some(9);
            view.push_row(Row::Failed(None));
            view.push_row(Row::Notice("Stopped.".into()));
            view.retry_turn.request = Some(original.clone());
            assert_eq!(view.retry_button(0), None);
            view.push_row(Row::Failed(None));
            assert_eq!(view.retry_button(2), Some(false));

            view.retry_turn.pending = true;
            assert_eq!(view.retry_button(2), Some(true));
            view.finish_retry(view.epoch, 2, Ok(RetryOutcome::Ineligible), cx);
            assert_eq!(crate::toast::shown(cx).as_deref(), Some(FAILURE));
            assert_eq!(view.retry_button(2), Some(false));
            assert!(!view.loading);
            assert_eq!(view.rows.len(), 3);
            let request = view.retry_turn.request.clone().unwrap();
            assert_eq!(request.source_run_id, original.source_run_id);
            assert_eq!(request.chat_id, original.chat_id);
            assert_ne!(request.operation_id, original.operation_id);
            assert!(!view.retry_turn.observe_first);
            view.retry_turn.pending = true;
            view.finish_retry(view.epoch, 2, Err(ClientError::Offline), cx);
            assert_eq!(crate::toast::shown(cx).as_deref(), Some(FAILURE));
            assert_eq!(view.retry_button(2), Some(false));
            assert_eq!(view.retry_turn.request.as_ref(), Some(&request));
            assert!(view.retry_turn.observe_first);

            view.retry_turn.pending = true;
            view.finish_retry(
                view.epoch,
                2,
                Ok(RetryOutcome::Accepted(RetryReceipt {
                    request,
                    run: StartedAgentRun {
                        run_id: "fresh-run".into(),
                        chat_id: 9,
                        title: "Review".into(),
                    },
                })),
                cx,
            );
            assert_eq!(view.run.as_ref().unwrap().run_id, "fresh-run");
            assert_eq!(view.retry_button(2), None);
            assert_eq!(view.rows.len(), 3);
        });
    }
}
