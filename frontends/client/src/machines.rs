use crate::connection::ClientError;
use kanto_contracts::machines::{
    IrohTicketInspection, KnownMachine, MachineConnectionInfo, PairedDevice, PairingOffer,
};
use std::future::Future;

/// Machine pairing and paired-device administration for the selected runtime.
pub trait MachinesConnection {
    fn device_name(&self) -> impl Future<Output = Result<String, ClientError>>;
    fn save_device_name(
        &self,
        expected: String,
        name: String,
    ) -> impl Future<Output = Result<String, ClientError>>;
    fn machine_connection_info(
        &self,
    ) -> impl Future<Output = Result<MachineConnectionInfo, ClientError>>;
    fn create_pairing_offer(&self) -> impl Future<Output = Result<PairingOffer, ClientError>>;
    fn create_setup_pairing_code(
        &self,
    ) -> impl Future<Output = Result<kanto_contracts::machines::SetupPairingCode, ClientError>>;
    fn redeem_setup_pairing_code(
        &self,
        code: &str,
    ) -> impl Future<Output = Result<PairingOffer, ClientError>>;
    fn paired_devices(&self) -> impl Future<Output = Result<Vec<PairedDevice>, ClientError>>;
    fn revoke_device(&self, device_id: String) -> impl Future<Output = Result<bool, ClientError>>;
}

/// The machines a browser reaches through the runtime serving it: that machine
/// first, then the ones the runtime paired with (`kanto_api::known_machines`).
pub trait KnownMachinesConnection {
    fn known_machines(&self) -> impl Future<Output = Result<Vec<KnownMachine>, ClientError>>;
    fn reconnect_machine(
        &self,
        id: String,
    ) -> impl Future<Output = Result<KnownMachine, ClientError>>;
    fn inspect_machine_ticket(
        &self,
        ticket: String,
    ) -> impl Future<Output = Result<IrohTicketInspection, ClientError>>;
    fn add_machine(
        &self,
        ticket: String,
    ) -> impl Future<Output = Result<KnownMachine, ClientError>>;
    fn set_up_machine(
        &self,
        ticket: String,
        username: String,
        password: String,
    ) -> impl Future<Output = Result<KnownMachine, ClientError>>;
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
impl<T: Transport> MachinesConnection for ServiceConnection<T> {
    async fn device_name(&self) -> Result<String, ClientError> {
        self.json("/api/machines/device/name", json!({})).await
    }
    async fn save_device_name(
        &self,
        expected: String,
        name: String,
    ) -> Result<String, ClientError> {
        self.json(
            "/api/machines/device/name/save",
            json!({"expected":expected,"name":name}),
        )
        .await
    }
    async fn machine_connection_info(&self) -> Result<MachineConnectionInfo, ClientError> {
        self.json("/api/machines/connection", json!({})).await
    }
    async fn create_pairing_offer(&self) -> Result<PairingOffer, ClientError> {
        self.json("/api/machines/pairing/create", json!({})).await
    }
    async fn create_setup_pairing_code(
        &self,
    ) -> Result<kanto_contracts::machines::SetupPairingCode, ClientError> {
        self.json("/api/setup/machines/pair-code/create", json!({}))
            .await
    }

    async fn redeem_setup_pairing_code(&self, code: &str) -> Result<PairingOffer, ClientError> {
        self.json(
            "/api/setup/machines/pair-code/redeem",
            json!({ "code": code }),
        )
        .await
    }

    async fn paired_devices(&self) -> Result<Vec<PairedDevice>, ClientError> {
        self.json("/api/machines/devices", json!({})).await
    }
    async fn revoke_device(&self, device_id: String) -> Result<bool, ClientError> {
        self.json(
            "/api/machines/devices/revoke",
            json!({ "device_id": device_id }),
        )
        .await
    }
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: Transport> KnownMachinesConnection for ServiceConnection<T> {
    async fn known_machines(&self) -> Result<Vec<KnownMachine>, ClientError> {
        let machines: Vec<KnownMachine> = self.json("/api/machines/known", json!({})).await?;
        let here_first = machines.first().is_some_and(|here| here.id.is_none());
        if !here_first || machines.iter().skip(1).any(|machine| machine.id.is_none()) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(machines)
    }
    async fn reconnect_machine(&self, id: String) -> Result<KnownMachine, ClientError> {
        let machine: KnownMachine = self
            .json("/api/machines/known/reconnect", json!({ "id": id }))
            .await?;
        paired(machine, Some(&id))
    }
    async fn inspect_machine_ticket(
        &self,
        ticket: String,
    ) -> Result<IrohTicketInspection, ClientError> {
        self.json("/api/machines/known/inspect", json!({ "ticket": ticket }))
            .await
    }
    async fn add_machine(&self, ticket: String) -> Result<KnownMachine, ClientError> {
        let machine = self
            .json("/api/machines/known/add", json!({ "ticket": ticket }))
            .await?;
        paired(machine, None)
    }
    async fn set_up_machine(
        &self,
        ticket: String,
        username: String,
        password: String,
    ) -> Result<KnownMachine, ClientError> {
        let machine = self
            .json(
                "/api/machines/known/set-up",
                json!({ "ticket": ticket, "username": username, "password": password }),
            )
            .await?;
        paired(machine, None)
    }
}

/// A paired machine always has its pairing id, and the one asked for.
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
fn paired(machine: KnownMachine, expected: Option<&str>) -> Result<KnownMachine, ClientError> {
    match (machine.id.as_deref(), expected) {
        (Some(id), Some(expected)) if id != expected => Err(ClientError::InvalidResponse),
        (Some(_), _) => Ok(machine),
        (None, _) => Err(ClientError::InvalidResponse),
    }
}

#[cfg(all(
    test,
    any(
        feature = "native-client",
        feature = "browser-client",
        feature = "iroh-client",
        feature = "in-process-client"
    )
))]
mod tests;
