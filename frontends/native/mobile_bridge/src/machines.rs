//! Paired machines: pairing, saved connections and the runtime identity check.

use crate::api::MachineSummary;
use kanto_client::{
    configuration::ConfigurationConnection, identity::IdentityConnection, iroh::IrohConnection,
    machines::MachinesConnection, machines_client,
};
use kanto_contracts::{data_maintenance::RuntimeMetadata, machines::PairedDevice};
use std::{path::PathBuf, sync::OnceLock};

const DEFAULT_DEVICE_NAME: &str = "Android phone";

pub(crate) fn init_app_files(path: String) -> Result<(), String> {
    static DELIVERY: OnceLock<crate::runtime::AbortOnDrop> = OnceLock::new();
    machines_client::set_verified_data_dir(PathBuf::from(path)).map_err(describe)?;
    DELIVERY.get_or_init(|| crate::runtime::spawn_detached(machines_client::profile::maintain()));
    Ok(())
}

pub(crate) fn paired() -> Result<Vec<MachineSummary>, String> {
    let machines = machines_client::list_machines().map_err(describe)?;
    Ok(machines
        .into_iter()
        .map(|machine| MachineSummary {
            id: machine.profile.id,
            label: machine.profile.label,
            is_default: machine.is_default,
        })
        .collect())
}

pub(crate) fn is_pairing_ticket(ticket: &str) -> bool {
    machines_client::parse_ticket(ticket).is_ok()
}

pub(crate) async fn pair(ticket: String) -> Result<Option<MachineSummary>, String> {
    let (inspection, recovered) = machines_client::inspect_ticket_with_recovery(&ticket)
        .await
        .map_err(describe)?;
    let profile = if let Some(profile) = recovered {
        profile
    } else if inspection.purpose == "bootstrap_owner" {
        return Ok(None);
    } else {
        let device_name = tokio::task::spawn_blocking(machines_client::profile::saved_name)
            .await
            .map_err(describe)?
            .map_err(describe)?
            .unwrap_or_else(|| DEFAULT_DEVICE_NAME.to_owned());
        machines_client::pair_device(&ticket, device_name)
            .await
            .map_err(describe)?
    };
    Ok(Some(MachineSummary {
        id: profile.id,
        label: profile.label,
        is_default: false,
    }))
}

/// A connection to a saved machine. Dialing happens on the first request.
pub(crate) fn connection(machine_id: &str) -> Result<IrohConnection, String> {
    machines_client::saved_connection(machine_id).map_err(describe)
}

/// The runtime id an authenticated session reports, checked against the
/// principal saved with this pairing.
pub(crate) async fn runtime_id(
    machine_id: &str,
    connection: &IrohConnection,
) -> Result<String, String> {
    let principal = machines_client::paired_principal(machine_id).map_err(describe)?;
    let status = connection.auth_status().await.map_err(describe)?;
    let identity =
        kanto_client::iroh::paired_device_identity(status, &principal).map_err(describe)?;
    Ok(identity.runtime_id)
}

pub(crate) struct Details {
    pub machine_id: String,
    pub runtime_id: String,
    pub machine_name: Option<String>,
    pub platform: Option<String>,
    pub paired_device_count: u32,
}

pub(crate) async fn machine_details(machine_id: String) -> Result<Details, String> {
    let connection = connection(&machine_id)?;
    let runtime = runtime_id(&machine_id, &connection).await?;
    let (diagnostics, configuration, devices) = tokio::join!(
        connection.diagnostics_bundle(),
        connection.load_configuration(),
        connection.paired_devices(),
    );
    details(
        machine_id,
        runtime,
        diagnostics
            .map(|value| value.runtime_metadata)
            .map_err(describe),
        configuration.map_err(describe)?.machine_name,
        devices.map_err(describe),
    )
}

fn details(
    machine_id: String,
    runtime_id: String,
    metadata: Result<Option<RuntimeMetadata>, String>,
    machine_name: Option<String>,
    devices: Result<Vec<PairedDevice>, String>,
) -> Result<Details, String> {
    let invalid = || describe(kanto_client::connection::ClientError::InvalidResponse);
    let platform = match metadata? {
        Some(metadata) if metadata.runtime_id == runtime_id => Some(metadata.platform),
        Some(_) => return Err(invalid()),
        None => None,
    };
    let paired_device_count =
        u32::try_from(devices?.iter().filter(|d| d.enabled).count()).map_err(|_| invalid())?;
    Ok(Details {
        machine_id,
        runtime_id,
        machine_name,
        platform,
        paired_device_count,
    })
}

/// Makes a paired machine the one the app opens first.
pub(crate) fn set_default(id: &str) -> Result<(), String> {
    machines_client::set_default(id).map_err(describe)
}

/// Stops choosing a machine first; the app then picks its own.
pub(crate) fn clear_default() -> Result<(), String> {
    machines_client::clear_default().map_err(describe)
}

/// Removes a paired machine from this phone. The computer keeps its own record.
pub(crate) fn forget(id: &str) -> Result<(), String> {
    machines_client::forget(id).map_err(describe)
}

pub(crate) fn describe(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn details_keep_the_selected_runtime_facts_and_count_only_enabled_devices() {
        let metadata = RuntimeMetadata {
            runtime_id: "remote".into(),
            platform: "macos".into(),
        };
        let device = PairedDevice {
            id: "paired".into(),
            name: "Phone".into(),
            endpoint_id: "device".into(),
            enabled: true,
            last_seen_at: 0,
            paired_at: 0,
        };
        let revoked = PairedDevice {
            enabled: false,
            ..device.clone()
        };
        let view = details(
            "pairing".into(),
            "remote".into(),
            Ok(Some(metadata.clone())),
            Some("Office Mac".into()),
            Ok(vec![device, revoked]),
        )
        .unwrap();
        assert_eq!(view.machine_id, "pairing");
        assert_eq!(view.runtime_id, "remote");
        assert_eq!(view.machine_name.as_deref(), Some("Office Mac"));
        assert_eq!(view.platform.as_deref(), Some("macos"));
        assert_eq!(view.paired_device_count, 1);
        assert!(details(
            "pairing".into(),
            "another".into(),
            Ok(Some(metadata)),
            None,
            Ok(vec![])
        )
        .is_err());
    }

    #[test]
    fn a_failed_read_does_not_look_like_an_empty_machine() {
        for (metadata, devices) in [
            (Err("offline".into()), Ok(vec![])),
            (Ok(None), Err("offline".into())),
        ] {
            assert!(details("pairing".into(), "remote".into(), metadata, None, devices).is_err());
        }
    }
}
