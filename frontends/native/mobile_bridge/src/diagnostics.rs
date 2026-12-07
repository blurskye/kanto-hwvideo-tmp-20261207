//! The Diagnostics page's calls: what the connected machine reports about this phone's
//! sign-in and connection. They are read again each time the page checks.

use crate::api::DiagnosticsView;
use crate::machines::{self, describe};
use kanto_client::{identity::IdentityConnection, machines::MachinesConnection};

pub(crate) async fn bundle(machine_id: String) -> Result<String, String> {
    let connection = machines::connection(&machine_id)?;
    let view = connection.diagnostics_bundle().await.map_err(describe)?;
    serde_json::to_string(&view).map_err(describe)
}

pub(crate) async fn observe(machine_id: String) -> Result<DiagnosticsView, String> {
    let connection = machines::connection(&machine_id)?;
    let status = connection.auth_status().await.map_err(describe)?;
    let info = connection
        .machine_connection_info()
        .await
        .map_err(describe)?;
    Ok(DiagnosticsView {
        signed_in_as: status.username,
        runtime_id: status.runtime_id,
        endpoint_id: info.endpoint_id,
        address: info.address,
        protocol_version: info.protocol_version,
    })
}
