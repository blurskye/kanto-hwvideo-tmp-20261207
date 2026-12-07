use super::*;
#[cfg(target_os = "linux")]
mod shutdown;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::sync::Notify;

struct Allowed(AtomicBool);
impl DispatchGuard for Allowed {
    fn before_dispatch(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async {
            anyhow::ensure!(self.0.load(Ordering::SeqCst), "Tool grant revoked.");
            Ok(())
        })
    }
}

#[tokio::test]
async fn core_server_requests_are_answered_during_initialize_and_tool_calls() {
    let root = std::env::temp_dir().join(format!("kanto-mcp-ping-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let script = root.join("server.py");
    std::fs::write(&script, include_str!("../fixtures/server.py")).unwrap();
    let definition = McpDefinition {
        id: "ping".into(),
        label: "Ping fixture".into(),
        transport: kanto_contracts::mcp_settings::McpTransport::Stdio {
            executable: "python3".into(),
            arguments: vec![script.display().to_string(), "--ping".into()],
            project_id: String::new(),
            environment: vec![],
        },
    };
    let guard = Arc::new(Allowed(AtomicBool::new(true)));
    let (_stop, receiver) = watch::channel(false);
    let session = Session::connect(
        &definition,
        &root,
        &[],
        guard.clone(),
        receiver,
        std::future::pending(),
    )
    .await
    .unwrap();
    let result = session
        .call_tool("echo", &json!({"text":"pong"}), guard.clone())
        .await
        .unwrap();
    assert!(result["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("pong"));
    let result = session
        .call_tool(
            "echo",
            &json!({"action":"exit-after-response", "text":"last"}),
            guard,
        )
        .await
        .unwrap();
    assert!(result["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("last"));
    session.stop().await;
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn pool_bounds_idle_slots_without_evicting_active_handles() {
    let pool = Pool::default();
    let (active, _) = pool
        .slot("owner", "active", 1, Path::new("/active"))
        .unwrap();
    for n in 0..MAX_SESSIONS * 3 {
        pool.slot("owner", "server", 1, Path::new(&format!("/project-{n}")))
            .unwrap();
    }
    assert_eq!(pool.state.lock().unwrap().slots.len(), MAX_SESSIONS);
    assert!(Arc::ptr_eq(
        &active,
        &pool
            .slot("owner", "active", 1, Path::new("/active"))
            .unwrap()
            .0
    ));
    let busy: Vec<_> = (0..MAX_SESSIONS)
        .map(|n| pool.slot("owner", "busy", 1, Path::new(&format!("/busy-{n}"))))
        .collect();
    assert!(busy.last().unwrap().is_err());
}

#[derive(Default)]
struct ObserveWriter {
    checks: AtomicUsize,
    writer_entered: Notify,
}

impl DispatchGuard for ObserveWriter {
    fn before_dispatch(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async {
            if self.checks.fetch_add(1, Ordering::SeqCst) == 1 {
                self.writer_entered.notify_one();
            }
            Ok(())
        })
    }
}

#[tokio::test]
async fn queued_call_rechecks_grant_after_real_stdin_backpressure() {
    let root = std::env::temp_dir().join(format!("kanto-mcp-queue-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let script = root.join("server.py");
    std::fs::write(&script, include_str!("../fixtures/server.py")).unwrap();
    let definition = McpDefinition {
        id: "fixture".into(),
        label: "Fixture".into(),
        transport: kanto_contracts::mcp_settings::McpTransport::Stdio {
            executable: "python3".into(),
            arguments: vec![script.display().to_string()],
            project_id: String::new(),
            environment: vec![],
        },
    };
    let allowed = Arc::new(Allowed(AtomicBool::new(true)));
    let revoked = Arc::new(Allowed(AtomicBool::new(true)));
    let (_shutdown, shutdown) = watch::channel(false);
    let session = Arc::new(
        Session::connect(
            &definition,
            &root,
            &[],
            allowed.clone(),
            shutdown,
            std::future::pending(),
        )
        .await
        .unwrap(),
    );
    let pause = {
        let session = session.clone();
        let guard = allowed.clone();
        tokio::spawn(async move {
            session
                .call_tool("echo", &json!({"action":"pause"}), guard)
                .await
        })
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        while !root.join("paused").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let writer = Arc::new(ObserveWriter::default());
    let large = {
        let session = session.clone();
        let guard = writer.clone();
        tokio::spawn(async move {
            session
                .call_tool(
                    "echo",
                    &json!({"action":"large", "text":"x".repeat(1024*1024)}),
                    guard,
                )
                .await
        })
    };
    tokio::time::timeout(Duration::from_secs(5), writer.writer_entered.notified())
        .await
        .expect("writer did not enter the large request");
    let capacity = session.requests.max_capacity();
    assert_eq!(session.requests.capacity(), capacity);
    let queued = {
        let session = session.clone();
        let guard = revoked.clone();
        tokio::spawn(async move {
            session
                .call_tool("echo", &json!({"action":"revoked"}), guard)
                .await
        })
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        // The writer has already dequeued the large call. Only the revoked
        // request can now occupy the queue, and enqueue is after its ingress check.
        while session.requests.capacity() == capacity {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    revoked.0.store(false, Ordering::SeqCst);
    std::fs::write(root.join("resume"), "").unwrap();
    pause.await.unwrap().unwrap();
    large.await.unwrap().unwrap();
    assert!(queued
        .await
        .unwrap()
        .unwrap_err()
        .to_string()
        .contains("revoked"));
    assert!(!std::fs::read_to_string(root.join("calls.log"))
        .unwrap()
        .lines()
        .any(|line| line == "revoked"));
    session.stop().await;
    std::fs::remove_dir_all(root).unwrap();
}
