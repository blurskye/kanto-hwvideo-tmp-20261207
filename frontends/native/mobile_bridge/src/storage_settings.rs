//! Disk measurements and machine-owned paths for the phone's storage page.
use crate::machines::{self, describe};

pub(crate) async fn load(machine_id: String) -> Result<String, String> {
    let connection = machines::connection(&machine_id)?;
    let infrastructure = connection
        .load_infrastructure_settings()
        .await
        .map_err(describe)?;
    let usage = connection.storage_usage().await.map_err(describe)?;
    serde_json::to_string(&serde_json::json!({"infrastructure": infrastructure, "usage": usage}))
        .map_err(|e| e.to_string())
}
