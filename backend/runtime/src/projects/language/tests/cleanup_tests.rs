//! Disposable physical fake-server assertions, distinct from cleanup's
//! process-free custody/state tests. Never launch registered user servers.
use super::*;
use fixture_server::{assert_stopped, control, join_stopped, next};

#[tokio::test]
async fn maintenance_revokes_every_cached_caller_despite_one_failed_stop() {
    let f = Fixture::new().await;
    f.install_fake();
    let caller = f.caller().await;
    let a = f.open("main.rs", "first unsaved", "rust").await.document;
    let b = f.open("two.rs", "second unsaved", "rust").await.document;
    let c = f
        .open("main.rs", "missing cached caller", "rust")
        .await
        .document;
    let (a_doc, a_pids) = f.cached_fake(&a).await;
    let (b_doc, b_pids) = f.cached_fake(&b).await;
    let (c_doc, c_pids) = f.cached_fake(&c).await;
    let mut a_stops = control(&a_doc).await;
    let mut b_stops = control(&b_doc).await;
    let mut c_stops = control(&c_doc).await;
    c_doc.state.lock().await.server_caller.take();
    f.identity.revoke_session(&f.token).await.unwrap();
    let exercise = async {
        // Every cached stop arrives before we release any: no early-return or
        // sequential per-server timeout multiplication can satisfy this.
        let a = next(&mut a_stops).await;
        let b = next(&mut b_stops).await;
        let c = next(&mut c_stops).await;
        a.send(false).unwrap();
        let retry = next(&mut a_stops).await;
        b.send(true).unwrap();
        c.send(true).unwrap();
        retry
    };
    let (result, retry) = tokio::join!(f.service.maintenance(), exercise);
    let error = result.unwrap_err().to_string();
    assert!(error.contains("Language server stop is not confirmed"));
    assert!(
        !error.contains("Controlled cleanup"),
        "adapter errors are not public cleanup diagnostics"
    );
    assert_eq!(
        f.service.servers.available_permits(),
        7,
        "unconfirmed owner still consumes capacity"
    );
    for document in [&a_doc, &b_doc, &c_doc] {
        let state = document.state.lock().await;
        assert!(
            state.server.is_none()
                && state.server_caller.is_none()
                && state.server_permit.is_none()
        );
    }
    assert_stopped(&b_pids).await;
    assert_stopped(&c_pids).await;
    retry.send(true).unwrap();
    join_stopped(&f.service).await;
    assert_stopped(&a_pids).await;
    assert_eq!(f.service.servers.available_permits(), 8);
    f.service.maintenance().await.unwrap();
    assert!(f.service.close(&caller, b.clone()).await.is_err());
    let fresh = f
        .identity
        .issue_session(f.principal.user_id(), auth_now().unwrap())
        .await
        .unwrap();
    let fresh = LiveLanguageCaller::from_session(
        f.scope.runtime_id.clone(),
        f.identity.clone(),
        fresh.token,
    )
    .await
    .unwrap();
    f.service.close(&fresh, b).await.unwrap();
    f.service.shutdown().await.unwrap();
    f.service.shutdown().await.unwrap();
    assert_eq!(
        std::fs::read_to_string(f.root.join("project/main.rs")).unwrap(),
        "disk content\n"
    );
    std::fs::remove_dir_all(f.root).unwrap();
}

#[tokio::test]
async fn cancelled_shutdown_keeps_actual_server_until_it_is_joined() {
    let f = Fixture::new().await;
    f.install_fake();
    let version = f.open("main.rs", "retained unsaved", "rust").await.document;
    let (document, pids) = f.cached_fake(&version).await;
    let mut attempts = control(&document).await;
    let mut shutdown = Box::pin(f.service.shutdown());
    std::future::poll_fn(|cx| {
        assert!(std::future::Future::poll(shutdown.as_mut(), cx).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    let stop = next(&mut attempts).await;
    assert!(f.service.documents.lock().unwrap().is_empty());
    assert_eq!(f.service.servers.available_permits(), 7);
    assert!(
        std::path::Path::new(&format!("/proc/{}", pids[0])).exists(),
        "handshake has not authorized physical stop yet"
    );
    drop(shutdown); // Same custody loss hazard as dropping a host timeout future.
    let mut retry = Box::pin(f.service.shutdown());
    std::future::poll_fn(|cx| {
        assert!(
            std::future::Future::poll(retry.as_mut(), cx).is_pending(),
            "a drained document map cannot confirm the unsettled stop"
        );
        std::task::Poll::Ready(())
    })
    .await;
    drop(retry);
    assert_eq!(f.service.servers.available_permits(), 7);
    stop.send(true).unwrap();
    join_stopped(&f.service).await;
    assert_stopped(&pids).await;
    assert_eq!(f.service.servers.available_permits(), 8);
    // The joined server is really stopped, so a later shutdown reports clean.
    assert!(f.service.shutdown().await.is_ok());
    assert!(f.service.shutdown().await.is_ok());
    std::fs::remove_dir_all(f.root).unwrap();
}

#[tokio::test]
async fn physical_drain_is_idempotent_without_touching_the_other_runtime() {
    let first = Fixture::new_runtime("cleanup-runtime-a").await;
    let second = Fixture::new_runtime("cleanup-runtime-b").await;
    first.install_fake();
    second.install_fake();
    let a = first.open("main.rs", "A", "rust").await.document;
    let a2 = first.open("two.rs", "A2", "rust").await.document;
    let b = second.open("main.rs", "B", "rust").await.document;
    let (_, a_pids) = first.cached_fake(&a).await;
    let (_, a2_pids) = first.cached_fake(&a2).await;
    let (_, b_pids) = second.cached_fake(&b).await;
    assert_eq!(first.service.servers.available_permits(), 6);
    assert_eq!(second.service.servers.available_permits(), 7);
    first.service.lifecycle.request_stop();
    first.service.shutdown().await.unwrap();
    first.service.shutdown().await.unwrap();
    assert_eq!(first.service.servers.available_permits(), 8);
    assert!(first.service.documents.lock().unwrap().is_empty());
    assert_stopped(&a_pids).await;
    assert_stopped(&a2_pids).await;
    assert!(!second.service.lifecycle.is_stopping());
    assert_eq!(second.service.servers.available_permits(), 7);
    let (_, still_b_pids) = second.cached_fake(&b).await;
    assert_eq!(
        still_b_pids, b_pids,
        "B's real cached server remains usable and unchanged"
    );
    assert!(first
        .service
        .open(
            &first.caller().await,
            OpenDocument {
                scope: first.scope.clone(),
                path: "main.rs".into(),
                language: "rust".into(),
                revision: 1,
                content: "new".into()
            }
        )
        .await
        .is_err());
    second.service.shutdown().await.unwrap();
    second.service.shutdown().await.unwrap();
    assert_stopped(&b_pids).await;
    assert_eq!(second.service.servers.available_permits(), 8);
    first.finish().await;
    second.finish().await;
}

#[tokio::test]
async fn idle_eviction_transfers_actual_server_instead_of_releasing_unconfirmed_capacity() {
    let f = Fixture::new().await;
    f.install_fake();
    let version = f.open("main.rs", "unsaved idle", "rust").await.document;
    let (document, pids) = f.cached_fake(&version).await;
    let mut attempts = control(&document).await;
    *document.last_used.lock().unwrap() = Instant::now() - IDLE - Duration::from_secs(1);
    drop(document); // Idle eviction only owns otherwise unreferenced documents.
    f.service.evict_idle().unwrap();
    let stop = next(&mut attempts).await;
    assert!(f.service.documents.lock().unwrap().is_empty());
    assert_eq!(f.service.servers.available_permits(), 7);
    stop.send(true).unwrap();
    f.service.maintenance().await.unwrap();
    assert_stopped(&pids).await;
    assert_eq!(f.service.servers.available_permits(), 8);
    assert_eq!(
        std::fs::read_to_string(f.root.join("project/main.rs")).unwrap(),
        "disk content\n"
    );
    f.finish().await;
}
