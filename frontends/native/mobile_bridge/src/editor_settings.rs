//! Revisioned editor settings on the selected machine. Opening settings launches nothing.
use crate::machines::{self, describe};
use kanto_client::configuration::ConfigurationConnection;
use kanto_client::connection::ClientError;
use kanto_contracts::configuration::Configuration;

pub(crate) async fn load(machine_id: String) -> Result<String, String> {
    let connection = machines::connection(&machine_id)?;
    let value = connection.load_configuration().await.map_err(describe)?;
    serde_json::to_string(&value).map_err(|e| e.to_string())
}

pub(crate) async fn save(machine_id: String, configuration: String) -> Result<String, String> {
    let value: Configuration = serde_json::from_str(&configuration).map_err(|e| e.to_string())?;
    let connection = machines::connection(&machine_id)?;
    let saved = connection
        .save_configuration(value)
        .await
        .map_err(|error| match error {
            ClientError::Conflict => "settings_conflict".into(),
            other => describe(other),
        })?;
    serde_json::to_string(&saved).map_err(|e| e.to_string())
}
