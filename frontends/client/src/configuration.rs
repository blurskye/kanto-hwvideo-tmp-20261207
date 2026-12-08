//! Shared selected-machine configuration, captured revision required for writes.
pub mod operations;
use crate::connection::ClientError;
use kanto_contracts::configuration::Configuration;
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use kanto_contracts::configuration::{AgentDeletion, DeleteAgent, DeletedAgent};
use kanto_contracts::providers::model_rules::ModelRulesSnapshot;
use std::future::Future;

/// Revision-checked model rule reads and saves on the captured machine.
pub trait ModelRulesConnection {
    fn load_model_rules(&self) -> impl Future<Output = Result<ModelRulesSnapshot, ClientError>>;
    fn save_model_rules(
        &self,
        snapshot: ModelRulesSnapshot,
    ) -> impl Future<Output = Result<ModelRulesSnapshot, ClientError>>;
}
pub trait ConfigurationConnection {
    fn load_configuration(&self) -> impl Future<Output = Result<Configuration, ClientError>>;
    fn save_configuration(
        &self,
        configuration: Configuration,
    ) -> impl Future<Output = Result<Configuration, ClientError>>;
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use crate::service::{ServiceConnection, Transport};
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use serde_json::json;
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: Transport> ConfigurationConnection for ServiceConnection<T> {
    async fn load_configuration(&self) -> Result<Configuration, ClientError> {
        let mut value: Configuration = self.json("/api/app/configuration/load", json!({})).await?;
        if value.revision < 1 {
            return Err(ClientError::InvalidResponse);
        }
        clear_invalid_pictures(&mut value.agents);
        Ok(value)
    }
    async fn save_configuration(
        &self,
        configuration: Configuration,
    ) -> Result<Configuration, ClientError> {
        let revision = configuration
            .revision
            .checked_add(1)
            .ok_or(ClientError::InvalidRequest)?;
        let mut value: Configuration = self
            .json(
                "/api/app/configuration/save",
                json!({"configuration":configuration}),
            )
            .await?;
        if value.revision != revision {
            return Err(ClientError::InvalidResponse);
        }
        clear_invalid_pictures(&mut value.agents);
        Ok(value)
    }
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: Transport> ModelRulesConnection for ServiceConnection<T> {
    async fn load_model_rules(&self) -> Result<ModelRulesSnapshot, ClientError> {
        let view: ModelRulesSnapshot = self.json("/api/app/model-rules/load", json!({})).await?;
        if view.revision < 1 || !view.rules.valid() {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }

    async fn save_model_rules(
        &self,
        mut snapshot: ModelRulesSnapshot,
    ) -> Result<ModelRulesSnapshot, ClientError> {
        let expected = snapshot
            .revision
            .checked_add(1)
            .filter(|_| snapshot.revision >= 1 && snapshot.rules.valid())
            .ok_or(ClientError::InvalidRequest)?;
        snapshot.rules.remove_empty_scopes();
        let view: ModelRulesSnapshot = self
            .json("/api/app/model-rules/save", json!({"snapshot":snapshot}))
            .await?;
        if view.revision != expected || view.rules != snapshot.rules {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
pub(crate) fn clear_invalid_pictures(agents: &mut [kanto_contracts::configuration::StoredAgent]) {
    for agent in agents {
        if agent.icon.starts_with("data:") {
            kanto_platform::avatar::clear_invalid(&mut agent.icon);
        }
    }
}
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: Transport> ServiceConnection<T> {
    pub async fn preview_agent_deletion(&self, id: String) -> Result<AgentDeletion, ClientError> {
        self.json(
            "/api/app/configuration/agents/delete-preview",
            json!({"id": id}),
        )
        .await
    }

    pub async fn delete_agent(&self, request: DeleteAgent) -> Result<DeletedAgent, ClientError> {
        let expected = request.expected_revision;
        let mut deleted: DeletedAgent = self
            .json(
                "/api/app/configuration/agents/delete",
                json!({"request": request}),
            )
            .await?;
        if deleted.deletion.revision != expected
            || Some(deleted.configuration.revision) != expected.checked_add(1)
        {
            return Err(ClientError::InvalidResponse);
        }
        clear_invalid_pictures(&mut deleted.configuration.agents);
        Ok(deleted)
    }
}
