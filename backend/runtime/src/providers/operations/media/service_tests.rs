//! Media-service fixtures; no project-tool dispatch setup.
use crate::accepted_fixture;
mod dictation;
mod video;
use crate::{
    identity::caller::AuthenticatedCaller,
    resources::RuntimeResources,
    storage::db::test_support::{self, Fixture},
};
use tokio::{io::AsyncReadExt, net::TcpStream};

struct MediaProject {
    fixture: Fixture,
    resources: RuntimeResources,
    caller: AuthenticatedCaller,
    credentials: crate::credentials::CredentialCustody,
    id: String,
}
impl MediaProject {
    async fn unaccepted() -> Self {
        let fixture = Fixture::sqlite().await;
        test_support::seed_user(&fixture.database, "owner").await;
        let path = fixture.root.join("project");
        std::fs::create_dir(&path).unwrap();
        let (resources, caller) = accepted_fixture::resources(&fixture).await;
        accepted_fixture::connect_file_account(&resources, &caller).await;
        accepted_fixture::consent(&resources, &caller, 3, 8, 60).await;
        let grant = crate::projects::Projects::new(fixture.database.clone())
            .register(caller.principal(), path.to_str().unwrap())
            .await
            .unwrap();
        Self {
            credentials: resources.credentials.clone(),
            fixture,
            resources,
            caller,
            id: grant.id,
        }
    }
    async fn new() -> Self {
        let project = Self::unaccepted().await;
        let intent = serde_json::from_value(serde_json::json!({
            "chat_id":1,"prompt":"media fixture","access_scope":"workspace_write","workspace_id":project.id,
            "preferred_provider_id":"custom","preferred_model_id":"fixture","preferred_account_id":"fixture"
        })).unwrap();
        accepted_fixture::queue(&project.resources, &project.caller, intent, "effect-run").await;
        assert!(
            crate::runs::lifecycle::mark_running(&project.fixture.database, "effect-run")
                .await
                .unwrap()
        );
        project
    }
}
impl Drop for MediaProject {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.fixture.root);
    }
}

/// One HTTP request: the headers and the body that Content-Length names.
pub(crate) async fn read_request(socket: &mut TcpStream) -> String {
    let mut data = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let Ok(count) = socket.read(&mut chunk).await else {
            break;
        };
        if count == 0 {
            break;
        }
        data.extend_from_slice(&chunk[..count]);
        if let Some(end) = data.windows(4).position(|window| window == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&data[..end]).to_ascii_lowercase();
            let length = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .and_then(|value| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if data.len() >= end + 4 + length {
                break;
            }
        }
    }
    String::from_utf8_lossy(&data).into_owned()
}
