use crate::connection::Session;
use kanto_client::{connection::ResourceContext, http::HttpConnection};

pub(super) fn session() -> Session {
    Session::new(
        HttpConnection::new("http://127.0.0.1:1", "disposable-fixture")
            .unwrap()
            .into(),
        ResourceContext {
            runtime_id: "1234567890abcdef1234567890abcdef".into(),
            principal_id: "principal".into(),
            project_directory_id: Some("project".into()),
        },
    )
}
