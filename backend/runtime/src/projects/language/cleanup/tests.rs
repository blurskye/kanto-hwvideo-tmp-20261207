//! CleanupTasks/state tests only: no child process, configured server or OS proof.
use super::*;
use tokio::sync::{mpsc, oneshot, Semaphore};

async fn next(
    receiver: &mut mpsc::UnboundedReceiver<oneshot::Sender<bool>>,
) -> oneshot::Sender<bool> {
    tokio::time::timeout(Duration::from_secs(2), receiver.recv())
        .await
        .unwrap()
        .unwrap()
}
fn controlled(
    custody: &CleanupTasks,
    permits: &Arc<Semaphore>,
) -> mpsc::UnboundedReceiver<oneshot::Sender<bool>> {
    let (control, receive) = StopControl::new();
    custody.start(
        DocumentKey {
            id: "document".into(),
            principal: "owner".into(),
            scope: LanguageScope {
                runtime_id: "runtime".into(),
                project_directory_id: "project".into(),
                client_epoch: "client".into(),
                chat_id: None,
            },
        },
        Target::Cached(Cached {
            server: None,
            permit: Some(permits.clone().try_acquire_owned().unwrap()),
            control: Some(control),
        }),
    );
    receive
}
async fn settle(custody: &CleanupTasks) {
    tokio::time::timeout(Duration::from_secs(2), custody.join_stopped_for_test())
        .await
        .unwrap();
}

#[tokio::test]
async fn one_failed_stop_does_not_skip_any_owner_and_retry_restores_success() {
    let custody = CleanupTasks::new(RuntimeLifecycle::new_shared());
    let permits = Arc::new(Semaphore::new(8));
    let mut attempts: Vec<_> = (0..8).map(|_| controlled(&custody, &permits)).collect();
    // All eight attempts must arrive before any stop may finish. A sequential
    // stop loop cannot pass this handshake, regardless of its timeout length.
    let mut replies = Vec::new();
    for receiver in &mut attempts {
        replies.push(next(receiver).await);
    }
    replies.remove(0).send(false).unwrap();
    let retry = next(&mut attempts[0]).await;
    for reply in replies {
        reply.send(true).unwrap();
    }
    assert!(custody.wait().await.is_err());
    assert_eq!(
        permits.available_permits(),
        7,
        "failed owner keeps its original capacity"
    );
    assert_eq!(
        custody.jobs().len(),
        1,
        "all other owners were actually observed and joined"
    );
    let job = custody.jobs()[0].clone();
    assert!(*job.phase.borrow() == Phase::Failed);
    retry.send(true).unwrap();
    settle(&custody).await;
    assert!(*job.phase.borrow() == Phase::Stopped);
    assert_eq!(permits.available_permits(), 8);
    custody.wait().await.unwrap();
    let mut later = controlled(&custody, &permits);
    next(&mut later).await.send(true).unwrap();
    custody.wait().await.unwrap();
    assert!(custody.jobs().is_empty());
}

#[tokio::test]
async fn timed_out_observation_is_clean_once_the_stop_is_joined() {
    let custody = CleanupTasks::new(RuntimeLifecycle::new_shared());
    let permits = Arc::new(Semaphore::new(1));
    let mut attempts = controlled(&custody, &permits);
    let reply = next(&mut attempts).await;
    assert!(custody.wait_for(Duration::ZERO).await.is_err());
    assert_eq!(permits.available_permits(), 0);
    assert_eq!(custody.jobs().len(), 1);
    reply.send(true).unwrap();
    settle(&custody).await;
    assert_eq!(permits.available_permits(), 1);
    // The stop is joined and its job removed, so the later wait reports clean.
    assert!(custody.wait().await.is_ok());
    assert!(custody.jobs().is_empty());
}

#[tokio::test]
async fn cancelled_waiter_and_dropped_service_keep_the_exact_lifecycle_until_confirmation() {
    let lifecycle = RuntimeLifecycle::new_shared();
    let weak = Arc::downgrade(&lifecycle);
    let custody = CleanupTasks::new(lifecycle.clone());
    let history = custody.history.clone();
    lifecycle.request_stop();
    drop(lifecycle);
    let permits = Arc::new(Semaphore::new(1));
    let mut attempts = controlled(&custody, &permits);
    let reply = next(&mut attempts).await;
    let job = custody.jobs()[0].clone();
    let mut waiter = Box::pin(custody.wait());
    std::future::poll_fn(|cx| {
        assert!(std::future::Future::poll(waiter.as_mut(), cx).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    drop(waiter);
    assert!(
        !history.interrupted.load(Ordering::Acquire),
        "dropping a waiter alone is not a failure"
    );
    assert!(custody.wait_for(Duration::ZERO).await.is_err());
    drop(custody);
    assert!(
        weak.upgrade().is_some(),
        "retirement outlives composition and retains its leases"
    );
    assert_eq!(permits.available_permits(), 0);
    reply.send(true).unwrap();
    let mut phase = job.phase.subscribe();
    tokio::time::timeout(
        Duration::from_secs(2),
        phase.wait_for(|phase| *phase == Phase::Stopped),
    )
    .await
    .unwrap()
    .unwrap();
    job.observe(&history).await;
    assert!(job.joined.load(Ordering::Acquire));
    assert_eq!(permits.available_permits(), 1);
    assert!(
        weak.upgrade().is_none(),
        "only the confirmed retired owner releases the lifecycle"
    );
}

#[tokio::test]
async fn observation_includes_request_retirement_installed_after_its_first_snapshot() {
    let custody = CleanupTasks::new(RuntimeLifecycle::new_shared());
    let permits = Arc::new(Semaphore::new(2));
    let mut first = controlled(&custody, &permits);
    let first_stop = next(&mut first).await;
    let first_job = custody.jobs()[0].clone();
    let mut wait = Box::pin(custody.wait());
    std::future::poll_fn(|cx| {
        assert!(std::future::Future::poll(wait.as_mut(), cx).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    // Model the request-owned stream's synchronous transfer immediately before
    // its document lock releases to the shutdown job already being observed.
    let mut late = controlled(&custody, &permits);
    let late_stop = next(&mut late).await;
    first_stop.send(true).unwrap();
    tokio::time::timeout(
        Duration::from_secs(2),
        std::future::poll_fn(|cx| {
            assert!(
                std::future::Future::poll(wait.as_mut(), cx).is_pending(),
                "new actual owner cannot be skipped by an earlier snapshot"
            );
            if first_job.joined.load(Ordering::Acquire) {
                std::task::Poll::Ready(())
            } else {
                std::task::Poll::Pending
            }
        }),
    )
    .await
    .unwrap();
    assert_eq!(permits.available_permits(), 1);
    late_stop.send(true).unwrap();
    wait.await.unwrap();
    assert_eq!(permits.available_permits(), 2);
    assert!(custody.jobs().is_empty());
    custody.wait().await.unwrap();
}

#[tokio::test]
async fn clean_drain_is_idempotent_and_other_runtime_custody_is_independent() {
    let first = CleanupTasks::new(RuntimeLifecycle::new_shared());
    let second = CleanupTasks::new(RuntimeLifecycle::new_shared());
    assert!(!Arc::ptr_eq(&first.lifecycle, &second.lifecycle));
    let first_permits = Arc::new(Semaphore::new(1));
    let second_permits = Arc::new(Semaphore::new(1));
    let mut a = controlled(&first, &first_permits);
    let mut b = controlled(&second, &second_permits);
    let a_reply = next(&mut a).await;
    let b_reply = next(&mut b).await;
    first.lifecycle.request_stop();
    a_reply.send(true).unwrap();
    first.wait().await.unwrap();
    first.wait().await.unwrap();
    assert!(first.jobs().is_empty());
    assert_eq!(first_permits.available_permits(), 1);
    assert!(!second.lifecycle.is_stopping());
    assert_eq!(second_permits.available_permits(), 0);
    assert_eq!(second.jobs().len(), 1);
    b_reply.send(true).unwrap();
    second.wait().await.unwrap();
    second.wait().await.unwrap();
    assert_eq!(second_permits.available_permits(), 1);
}
