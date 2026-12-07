use super::*;
use crate::integrations::mcp::tests::{wait_for_descendant_exit, wait_for_leader_reaped};

#[tokio::test]
async fn pending_initialization_stops_within_owned_work_deadline_and_reaps_child() {
    use std::os::unix::fs::DirBuilderExt;
    let root = std::env::temp_dir().join(format!("kanto-mcp-start-stop-{}", uuid::Uuid::new_v4()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    let store = crate::storage::installed::DurableStore::connect("sqlite::memory:")
        .await
        .unwrap();
    let resources = crate::resources::RuntimeResources::from_store(store, &root).unwrap();
    let definition = McpDefinition {
        id: "held-init".into(),
        label: "Held initialization".into(),
        transport: kanto_contracts::mcp_settings::McpTransport::Stdio {
            executable: "/bin/sh".into(),
            arguments: vec![
                "-c".into(),
                concat!(
                    "read line; sleep 60 & child=$!; ",
                    "echo $$ > leader.pid; echo $child > child.pid; touch started; wait $child"
                )
                .into(),
            ],
            project_id: String::new(),
            environment: vec![],
        },
    };
    let pool = resources.handles.mcp_stdio.clone();
    let cwd = WorkingDirectory::new(&crate::projects::Directory::at(&root).unwrap()).unwrap();
    let connecting = tokio::spawn(async move {
        pool.connect(
            "owner",
            &definition,
            1,
            &cwd,
            &[],
            Arc::new(Allowed(AtomicBool::new(true))),
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !root.join("started").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let read_pid = |name| {
        std::fs::read_to_string(root.join(name))
            .unwrap()
            .trim()
            .parse::<i32>()
            .unwrap()
    };
    let leader = read_pid("leader.pid");
    let child = read_pid("child.pid");
    let report = tokio::time::timeout(
        Duration::from_secs(2),
        resources.shutdown_owned_work(Duration::from_secs(1)),
    )
    .await
    .unwrap();
    assert!(report.clean(), "{report:?}");
    assert!(connecting.await.unwrap().is_err());
    wait_for_leader_reaped(leader).await;
    wait_for_descendant_exit(child).await;
    std::fs::remove_dir_all(root).unwrap();
}
