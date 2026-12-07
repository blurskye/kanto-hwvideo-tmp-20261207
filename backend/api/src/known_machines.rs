//! Machines a browser can see: the one serving it, then the machines this
//! runtime paired with. A browser cannot hold an Iroh connection, so the runtime
//! pairs as a device itself, with the same client code a native app uses, and
//! keeps those pairings in its own files under `machines/` in its data folder.
//! Each machine is checked when listed; Reconnect checks one again.
use dioxus::prelude::*;
use kanto_contracts::machines::{IrohTicketInspection, KnownMachine};

#[cfg(feature = "server")]
use crate::machines::MachineIngress;
#[cfg(feature = "server")]
use dioxus::server::axum::Extension;
#[cfg(feature = "server")]
use kanto_runtime::identity::Principal;

/// This machine first, then every paired one, each just checked.
#[post("/api/machines/known", principal: Extension<Principal>, ingress: Option<Extension<MachineIngress>>)]
pub async fn known_machines() -> Result<Vec<KnownMachine>, ServerFnError> {
    #[cfg(feature = "iroh")]
    {
        roster::admit(&principal.0, ingress).await?;
        roster::list().await.map_err(roster::unavailable)
    }
    #[cfg(not(feature = "iroh"))]
    Err(ServerFnError::new(
        "Iroh is unavailable in this runtime build.",
    ))
}

/// Check one paired machine again now.
#[post("/api/machines/known/reconnect", principal: Extension<Principal>, ingress: Option<Extension<MachineIngress>>)]
pub async fn reconnect_machine(id: String) -> Result<KnownMachine, ServerFnError> {
    #[cfg(feature = "iroh")]
    {
        roster::admit(&principal.0, ingress).await?;
        roster::reconnect(id).await.map_err(roster::unavailable)
    }
    #[cfg(not(feature = "iroh"))]
    {
        let _ = id;
        Err(ServerFnError::new(
            "Iroh is unavailable in this runtime build.",
        ))
    }
}

/// Read a pairing code from another machine: whose it is, and whether that
/// machine still needs its owner set up.
#[post("/api/machines/known/inspect", principal: Extension<Principal>, ingress: Option<Extension<MachineIngress>>)]
pub async fn inspect_machine_ticket(ticket: String) -> Result<IrohTicketInspection, ServerFnError> {
    #[cfg(feature = "iroh")]
    {
        roster::admit(&principal.0, ingress).await?;
        kanto_client::machines_client::inspect_ticket(&ticket)
            .await
            .map_err(roster::refused)
    }
    #[cfg(not(feature = "iroh"))]
    {
        let _ = ticket;
        Err(ServerFnError::new(
            "Iroh is unavailable in this runtime build.",
        ))
    }
}

/// Pair with a machine that already has an owner, using its pairing code.
#[post("/api/machines/known/add", principal: Extension<Principal>, ingress: Option<Extension<MachineIngress>>)]
pub async fn add_machine(ticket: String) -> Result<KnownMachine, ServerFnError> {
    #[cfg(feature = "iroh")]
    {
        roster::admit(&principal.0, ingress).await?;
        roster::add(ticket).await.map_err(roster::refused)
    }
    #[cfg(not(feature = "iroh"))]
    {
        let _ = ticket;
        Err(ServerFnError::new(
            "Iroh is unavailable in this runtime build.",
        ))
    }
}

/// Set up a new machine's owner account through its pairing code, then pair with it.
#[post("/api/machines/known/set-up", principal: Extension<Principal>, ingress: Option<Extension<MachineIngress>>)]
pub async fn set_up_machine(
    ticket: String,
    username: String,
    password: String,
) -> Result<KnownMachine, ServerFnError> {
    #[cfg(feature = "iroh")]
    {
        roster::admit(&principal.0, ingress).await?;
        roster::set_up(ticket, username, password)
            .await
            .map_err(roster::refused)
    }
    #[cfg(not(feature = "iroh"))]
    {
        let _ = (ticket, username, password);
        Err(ServerFnError::new(
            "Iroh is unavailable in this runtime build.",
        ))
    }
}

#[cfg(feature = "iroh")]
mod roster {
    use super::*;
    use kanto_client::machines_client;
    use kanto_client::setup::SetupConnection;
    use kanto_contracts::machines::{ClaimRemoteOwnerRequest, SavedMachine};
    use kanto_contracts::setup::SetupState;
    use std::{collections::BTreeMap, time::Duration};

    /// How long a list waits for each machine.
    const LIST_WAIT: Duration = Duration::from_secs(4);
    /// How long Reconnect and a new pairing wait.
    const CHECK_WAIT: Duration = Duration::from_secs(12);
    /// The last answer from each machine, beside the pairings.
    const CONTACTS_FILE: &str = "machine-contacts.json";

    /// Serializes changes to the contacts file.
    static CONTACTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
    struct Contact {
        last_seen_at: Option<i64>,
        name: Option<String>,
        os: Option<String>,
    }

    /// Administrators only. Points the client code at the runtime's own files first.
    pub(super) async fn admit(
        principal: &Principal,
        ingress: Option<Extension<MachineIngress>>,
    ) -> Result<(), ServerFnError> {
        let Extension(ingress) =
            ingress.ok_or_else(|| ServerFnError::new("Machine endpoint is unavailable."))?;
        ingress
            .service
            .require_admin(principal)
            .await
            .map_err(|_| {
                ServerFnError::new("Machine operation rejected. Check your access and retry.")
            })?;
        let folder = crate::resources::current()
            .map_err(unavailable)?
            .data_dir
            .join("machines");
        machines_client::set_verified_data_dir(folder).map_err(unavailable)
    }

    pub(super) fn unavailable(_: anyhow::Error) -> ServerFnError {
        ServerFnError::new("Machines are unavailable right now.")
    }

    /// Pairing failures say what to fix (an old code, a wrong password).
    pub(super) fn refused(error: anyhow::Error) -> ServerFnError {
        ServerFnError::new(error.to_string())
    }

    async fn this_name() -> anyhow::Result<String> {
        let database = crate::resources::store().await?.database;
        Ok(kanto_runtime::configuration::service::machine_name(&database).await)
    }

    fn now() -> Option<i64> {
        crate::auth::http::now().ok()
    }

    async fn saved() -> anyhow::Result<Vec<SavedMachine>> {
        tokio::task::spawn_blocking(machines_client::list_machines).await?
    }

    pub(super) async fn list() -> anyhow::Result<Vec<KnownMachine>> {
        let here = KnownMachine {
            id: None,
            name: this_name().await?,
            os: Some(std::env::consts::OS.into()),
            online: true,
            last_seen_at: now(),
        };
        let others = futures_util::future::join_all(
            saved()
                .await?
                .into_iter()
                .map(|machine| check(machine, LIST_WAIT)),
        )
        .await;
        Ok(std::iter::once(here).chain(others).collect())
    }

    pub(super) async fn reconnect(id: String) -> anyhow::Result<KnownMachine> {
        let machine = saved()
            .await?
            .into_iter()
            .find(|machine| machine.profile.id == id)
            .ok_or(machines_client::MachineNotPaired)?;
        Ok(check(machine, CHECK_WAIT).await)
    }

    pub(super) async fn add(ticket: String) -> anyhow::Result<KnownMachine> {
        let profile = machines_client::pair_device(&ticket, this_name().await?).await?;
        reconnect(profile.id).await
    }

    pub(super) async fn set_up(
        ticket: String,
        username: String,
        password: String,
    ) -> anyhow::Result<KnownMachine> {
        let profile = machines_client::claim_owner(ClaimRemoteOwnerRequest {
            ticket,
            username,
            password,
            device_name: this_name().await?,
        })
        .await?;
        reconnect(profile.id).await
    }

    /// Online when the machine accepts this pairing and answers within `wait`.
    async fn check(machine: SavedMachine, wait: Duration) -> KnownMachine {
        let profile = machine.profile;
        let answer = tokio::time::timeout(wait, async {
            let connection = machines_client::connect(&profile.id).await.ok()?;
            connection
                .verify_paired_device(&profile.user_id)
                .await
                .ok()?;
            connection.setup_status().await.ok()
        })
        .await
        .ok()
        .flatten();
        let contact = remember(&profile.id, answer.as_ref()).await;
        KnownMachine {
            id: Some(profile.id),
            name: contact.name.unwrap_or(profile.label),
            os: contact.os,
            online: answer.is_some(),
            last_seen_at: contact.last_seen_at,
        }
    }

    /// Record an answer and return what is known of the machine. A machine that
    /// did not answer keeps its last answer.
    async fn remember(id: &str, answer: Option<&SetupState>) -> Contact {
        let _turn = CONTACTS.lock().await;
        let id = id.to_owned();
        let answer = answer.map(|state| (state.machine_name.clone(), state.machine_os.clone()));
        let seen = now();
        tokio::task::spawn_blocking(move || -> anyhow::Result<Contact> {
            let path = machines_client::data_dir()?.join(CONTACTS_FILE);
            let mut contacts: BTreeMap<String, Contact> = match std::fs::read(&path) {
                Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
                Err(error) => return Err(error.into()),
            };
            let Some((name, os)) = answer else {
                return Ok(contacts.remove(&id).unwrap_or_default());
            };
            let paired = machines_client::list_machines()?;
            contacts.retain(|key, _| paired.iter().any(|machine| &machine.profile.id == key));
            let contact = Contact {
                last_seen_at: seen,
                name: Some(name),
                os: Some(os),
            };
            contacts.insert(id, contact.clone());
            kanto_platform::private_file::write_private(&path, &serde_json::to_vec(&contacts)?)?;
            Ok(contact)
        })
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default()
    }
}
