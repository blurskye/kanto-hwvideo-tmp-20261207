use crate::connection::ClientError;
use kanto_contracts::setup::{SetupDefaults, SetupOutcome, SetupState};
use std::future::Future;

pub trait SetupConnection {
    fn suggest_project_folders(
        &self,
    ) -> impl Future<Output = Result<Vec<kanto_contracts::setup::SuggestedProjectFolder>, ClientError>>;
    fn setup_status(&self) -> impl Future<Output = Result<SetupState, ClientError>>;
    fn complete_setup(
        &self,
        outcome: SetupOutcome,
    ) -> impl Future<Output = Result<(), ClientError>>;
    fn reset_setup(&self) -> impl Future<Output = Result<(), ClientError>>;
    fn save_setup_defaults(
        &self,
        defaults: SetupDefaults,
    ) -> impl Future<Output = Result<(), ClientError>>;
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
mod transport {
    use super::*;
    use crate::service::{ServiceConnection, Transport};
    use serde_json::json;

    impl<T: Transport> SetupConnection for ServiceConnection<T> {
        async fn suggest_project_folders(
            &self,
        ) -> Result<Vec<kanto_contracts::setup::SuggestedProjectFolder>, ClientError> {
            self.json("/api/setup/projects/suggest", json!({})).await
        }

        async fn setup_status(&self) -> Result<SetupState, ClientError> {
            self.json("/api/setup/status", json!({})).await
        }

        async fn complete_setup(&self, outcome: SetupOutcome) -> Result<(), ClientError> {
            self.json("/api/setup/complete", json!({ "outcome": outcome }))
                .await
        }

        async fn reset_setup(&self) -> Result<(), ClientError> {
            self.json("/api/setup/reset", json!({})).await
        }

        async fn save_setup_defaults(&self, defaults: SetupDefaults) -> Result<(), ClientError> {
            self.json("/api/setup/defaults", json!({ "defaults": defaults }))
                .await
        }
    }
}
