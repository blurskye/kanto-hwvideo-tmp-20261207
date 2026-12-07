//! The Access & devices page's calls: the devices paired with the connected machine, revoking
//! one, and a pairing ticket for another phone.

use crate::api::{DeviceRow, PairingOfferView};
use crate::machines::{self, describe};
use kanto_client::machines::MachinesConnection;

pub(crate) async fn paired_devices(machine_id: String) -> Result<Vec<DeviceRow>, String> {
    let connection = machines::connection(&machine_id)?;
    let devices = connection.paired_devices().await.map_err(describe)?;
    Ok(devices
        .into_iter()
        .map(|device| DeviceRow {
            id: device.id,
            name: device.name,
            enabled: device.enabled,
        })
        .collect())
}

pub(crate) async fn revoke(machine_id: String, device_id: String) -> Result<bool, String> {
    let connection = machines::connection(&machine_id)?;
    connection.revoke_device(device_id).await.map_err(describe)
}

pub(crate) async fn pairing_offer(machine_id: String) -> Result<PairingOfferView, String> {
    let connection = machines::connection(&machine_id)?;
    let offer = connection.create_pairing_offer().await.map_err(describe)?;
    Ok(PairingOfferView {
        ticket: offer.ticket,
        expires_at: offer.expires_at,
    })
}
