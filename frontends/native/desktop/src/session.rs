//! Startup against the installed runtime: attach to the local daemon (starting it
//! when needed) and use this computer's owner session. The daemon signs the owner
//! in itself, so there is no sign-in screen here.

use kanto_client::connection::ClientError;
use kanto_client::iroh::PairedDeviceIdentity;
use kanto_client::local::{ensure_default_running, LocalDaemon};
use kanto_client::native::NativeConnection;

/// None is this computer; Some is a saved pairing key.
pub type MachineKey = Option<String>;

/// An authenticated connection to this computer or a paired machine.
#[derive(Clone)]
pub struct Session {
    pub connection: NativeConnection,
    pub machine: MachineKey,
    /// The runtime the connection is signed in to.
    pub runtime_id: String,
}

impl Session {
    /// Paired chats use the saved pairing; local chats use the installation ID checked at attach.
    pub(crate) fn last_chat_key(&self) -> String {
        self.machine
            .clone()
            .unwrap_or_else(|| format!("local:{}", self.runtime_id))
    }

    pub fn same_machine(&self, other: &Self) -> bool {
        self.machine == other.machine
            && if self.machine.is_some() {
                self.connection.paired_endpoint_id() == other.connection.paired_endpoint_id()
            } else {
                self.runtime_id == other.runtime_id
            }
    }

    /// Verify the saved device credential before mounting a paired machine's features.
    pub async fn paired(id: &str) -> Result<Self, String> {
        Self::verified_pairing(id)
            .await
            .map(|(session, _)| session)
            .map_err(|error| error.to_string())
    }

    pub(crate) async fn verified_pairing(
        id: &str,
    ) -> Result<(Self, PairedDeviceIdentity), ClientError> {
        let principal = kanto_client::machines_client::paired_principal(id)
            .map_err(|_| ClientError::Offline)?;
        let connection = kanto_client::machines_client::saved_connection(id)
            .map_err(|_| ClientError::Offline)?;
        let identity = connection.verify_paired_device(&principal).await?;
        let session = Self {
            connection: connection.into(),
            machine: Some(id.to_owned()),
            runtime_id: identity.runtime_id.clone(),
        };
        Ok((session, identity))
    }
}

/// Read startup state without minting a credential. Safe to retry after a lost read.
pub async fn read_startup() -> Result<(LocalDaemon, Option<Session>), ()> {
    let daemon = ensure_default_running().await.map_err(|_| ())?;
    let saved = daemon.saved_connection().await.map_err(|_| ())?;
    let session = saved.map(|(_, connection)| Session {
        connection: connection.into(),
        machine: None,
        runtime_id: daemon.runtime_id().to_owned(),
    });
    Ok((daemon, session))
}

/// Use a verified saved credential, or sign in once. An uncertain sign-in is not replayed.
pub async fn sign_in((daemon, saved): (LocalDaemon, Option<Session>)) -> Result<Session, ()> {
    if let Some(session) = saved {
        return Ok(session);
    }
    let (_, connection) = daemon.connection().await.map_err(|_| ())?;
    Ok(Session {
        connection: connection.into(),
        machine: None,
        runtime_id: daemon.runtime_id().to_owned(),
    })
}
