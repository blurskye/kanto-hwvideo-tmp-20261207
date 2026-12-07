//! Installed server metadata and the installation owner's update operations.
use crate::machines::{self, describe};
use kanto_client::update_metadata::UpdateMetadataConnection;
use kanto_contracts::update_metadata::ApplyUpdate;

pub(crate) async fn load(machine_id: String) -> Result<String, String> {
    let connection = machines::connection(&machine_id)?;
    let value = connection.installation_metadata().await.map_err(describe)?;
    serde_json::to_string(&value).map_err(|e| e.to_string())
}

pub(crate) async fn licences(machine_id: String) -> Result<String, String> {
    let connection = machines::connection(&machine_id)?;
    let value = connection.installation_licences().await.map_err(describe)?;
    serde_json::to_string(&value).map_err(|e| e.to_string())
}

pub(crate) async fn check(machine_id: String, revision: u64) -> Result<String, String> {
    let connection = machines::connection(&machine_id)?;
    let value = connection.check_update(revision).await.map_err(describe)?;
    serde_json::to_string(&value).map_err(|e| e.to_string())
}

pub(crate) async fn preview(
    machine_id: String,
    revision: u64,
    candidate_id: String,
) -> Result<String, String> {
    let connection = machines::connection(&machine_id)?;
    let value = connection
        .preview_update(revision, candidate_id)
        .await
        .map_err(describe)?;
    serde_json::to_string(&value).map_err(|e| e.to_string())
}

pub(crate) async fn apply(machine_id: String, request: String) -> Result<String, String> {
    let request: ApplyUpdate = serde_json::from_str(&request).map_err(|e| e.to_string())?;
    let connection = machines::connection(&machine_id)?;
    let value = connection.apply_update(request).await.map_err(describe)?;
    serde_json::to_string(&value).map_err(|e| e.to_string())
}

pub(crate) async fn status(machine_id: String, operation_id: String) -> Result<String, String> {
    let connection = machines::connection(&machine_id)?;
    let value = connection
        .update_status(operation_id)
        .await
        .map_err(describe)?;
    serde_json::to_string(&value).map_err(|e| e.to_string())
}
