//! Client-side machine pairing and registry for native clients.
//!
//! Compiled without the `server` feature so native shells (Android, desktop)
//! can pair with a host directly and remember the machines they trust. All
//! Iroh work — ticket parsing, endpoint identity, dialing, device credentials —
//! stays behind this module; callers only see opaque profiles.
//!
//! Machine records live in `client-profiles.json` under [`data_dir`], written
//! 0600. Every change to them is read, modified and rewritten while holding
//! `client-profiles.lock`, so concurrent writers never lose each other's update.
//! The device profile ([`profile`]) does the same under `device-profile.lock`;
//! the two locks are never held together.
//! The device secret is transport-only and never leaves this module.

pub mod profile;

use std::{path::PathBuf, sync::OnceLock};

use base64::Engine;
use kanto_contracts::machines::{
    ClaimRemoteOwnerRequest, IrohTicketInspection, RemoteServerProfile, SavedMachine,
};
use kanto_iroh_transport::{
    identity::{encode, load_or_create_secret, random_id},
    inspection::{fingerprint, parse_live_ticket, response_error},
    BootstrapClient, BootstrapRequest, BootstrapResponse, ControlRequest, ControlResponse,
    EndpointAddr, EndpointId, KantoTicket, NetworkMode, PROTOCOL_VERSION,
};
use kanto_platform::clock::unix_timestamp;
use kanto_platform::private_file::{lock_private, write_private};
use rand::Rng;

use crate::identity::valid_paired_principal;
use crate::iroh::IrohConnection;

/// Machine records file. The name predates the registry DTO and stays stable so
/// existing daemon-side pairings are never lost.
pub(crate) const CLIENT_PROFILES_FILE: &str = "client-profiles.json";
/// Stable companion that carries the registry lock: every write replaces the
/// registry file, so a lock on its own inode would exclude nobody.
const CLIENT_PROFILES_LOCK_FILE: &str = "client-profiles.lock";
const CLIENT_SECRET_FILE: &str = "iroh-client-secret";

static CLIENT_DIR: OnceLock<PathBuf> = OnceLock::new();
// One endpoint for this native installation, shared across independent peer
// credentials. Rebinding the same key for background delivery would compete
// with the foreground connection at the relay. Owned for the process lifetime.
static CLIENT: tokio::sync::OnceCell<BootstrapClient> = tokio::sync::OnceCell::const_new();

/// Actual shell-initialized custody only; never environment/HOME fallback.
pub fn initialized_data_dir() -> Option<PathBuf> {
    CLIENT_DIR.get().cloned()
}

/// Set the writable client directory once. An earlier different root is never
/// replaced, and initialization failure cannot silently select another directory.
pub fn set_verified_data_dir(path: PathBuf) -> anyhow::Result<()> {
    anyhow::ensure!(
        path.is_absolute(),
        "The native app files directory must be absolute."
    );
    match CLIENT_DIR.set(path.clone()) {
        Ok(()) => Ok(()),
        Err(_) => {
            anyhow::ensure!(
                CLIENT_DIR.get() == Some(&path),
                "The captured native files directory differs; no replacement was selected."
            );
            Ok(())
        }
    }
}

/// Resolve the client directory: explicit shell path, then desktop environment
/// overrides/home. Android requires its actual initialized app files directory.
pub fn data_dir() -> anyhow::Result<PathBuf> {
    if let Some(path) = CLIENT_DIR.get() {
        return Ok(path.clone());
    }
    #[cfg(target_os = "android")]
    anyhow::bail!(
        "Android app files custody is not initialized; no fallback directory was selected."
    );
    #[cfg(not(target_os = "android"))]
    {
        if let Some(path) = std::env::var_os("KANTO_CLIENT_DIR") {
            return Ok(path.into());
        }
        kanto_platform::paths::default_data_dir()
    }
}

/// Publishes a device settings file beside the native client's other records.
pub fn write_device_setting(file_name: &str, bytes: &[u8]) -> anyhow::Result<()> {
    let mut components = std::path::Path::new(file_name).components();
    anyhow::ensure!(
        matches!(components.next(), Some(std::path::Component::Normal(_)))
            && components.next().is_none(),
        "Expected a device settings file name."
    );
    write_private(&data_dir()?.join(file_name), bytes)
}

#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub(crate) struct StoredProfile {
    pub(crate) profile: RemoteServerProfile,
    pub(crate) endpoint_ticket: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    invitation_id: Option<[u8; 16]>,
    #[serde(default)]
    pub(crate) device_secret: String,
    #[serde(default)]
    pub(crate) pending: bool,
    #[serde(default)]
    pub(crate) default: bool,
}

fn saved_fingerprint(endpoint_id: &str) -> String {
    endpoint_id
        .parse::<EndpointId>()
        .map_or_else(|_| "Unknown".into(), |id| fingerprint(&id.to_string()))
}

impl StoredProfile {
    fn routing_address(&self) -> anyhow::Result<kanto_iroh_transport::EndpointAddr> {
        let address = kanto_iroh_transport::parse_endpoint(&self.endpoint_ticket)?;
        anyhow::ensure!(
            address.id.to_string() == self.profile.endpoint_id,
            "The saved routing address does not match the paired endpoint."
        );
        Ok(address)
    }

    fn device_secret(&self) -> anyhow::Result<[u8; 32]> {
        let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let mut secret = [0_u8; 32];
        anyhow::ensure!(
            matches!(
                engine.decode_slice(self.device_secret.trim(), &mut secret),
                Ok(32)
            ),
            "The stored device credential is invalid."
        );
        Ok(secret)
    }
}

/// Every paired machine, newest record last, with its default marker.
pub fn list_machines() -> anyhow::Result<Vec<SavedMachine>> {
    Ok(read_profiles()?
        .into_iter()
        .filter(|stored| !stored.pending)
        .map(|mut stored| {
            stored.profile.endpoint_fingerprint = saved_fingerprint(&stored.profile.endpoint_id);
            SavedMachine {
                profile: stored.profile,
                is_default: stored.default,
            }
        })
        .collect())
}

/// The machine the shell should connect to on launch, when one is marked.
pub fn default_machine() -> anyhow::Result<Option<SavedMachine>> {
    Ok(list_machines()?
        .into_iter()
        .find(|machine| machine.is_default))
}

/// Mark one machine as the launch default.
pub fn set_default(id: &str) -> anyhow::Result<()> {
    let _lock = lock_profiles()?;
    let stored = read_profiles()?;
    anyhow::ensure!(
        stored
            .iter()
            .any(|saved| saved.profile.id == id && !saved.pending),
        "That machine is not paired."
    );
    let mut stored = stored;
    for saved in &mut stored {
        saved.default = !saved.pending && saved.profile.id == id;
    }
    write_profiles(&stored)
}

/// Open the app with the machine picker instead of an automatic connection.
pub fn clear_default() -> anyhow::Result<()> {
    let _lock = lock_profiles()?;
    let mut stored = read_profiles()?;
    for saved in &mut stored {
        saved.default = false;
    }
    write_profiles(&stored)
}

/// Forget a machine and its device credential on this device.
pub fn forget(id: &str) -> anyhow::Result<()> {
    let _lock = lock_profiles()?;
    let mut stored = read_profiles()?;
    let before = stored.len();
    stored.retain(|saved| saved.profile.id != id);
    anyhow::ensure!(stored.len() != before, "That machine is not paired.");
    write_profiles(&stored)
}

/// Parses an invitation and checks protocol compatibility without contacting the machine.
pub fn parse_ticket(value: &str) -> anyhow::Result<KantoTicket> {
    let ticket = value.parse::<KantoTicket>().map_err(|_| {
        anyhow::anyhow!("That isn't a pairing ticket; copy it again from the other machine.")
    })?;
    anyhow::ensure!(
        ticket.supports_current_protocol(),
        "This pairing ticket is from a different Kanto Bot version; update both machines."
    );
    Ok(ticket)
}

/// Verify a one-time ticket and show the server identity it belongs to.
pub async fn inspect_ticket(ticket: &str) -> anyhow::Result<IrohTicketInspection> {
    let parsed = parse_ticket(ticket)?;
    let client = native_client().await?;
    if let Some((saved, server_name, _)) = interrupted_pairing(&client, &parsed).await? {
        return Ok(IrohTicketInspection {
            server_name,
            endpoint_fingerprint: saved_fingerprint(&saved.profile.endpoint_id),
            endpoint_id: saved.profile.endpoint_id,
            purpose: "pair_device".into(),
            expires_at: parsed.expires_at(),
            owner_configured: true,
        });
    }
    let ticket = parse_live_ticket(ticket, unix_timestamp())?;
    Ok(kanto_iroh_transport::inspection::inspect_ticket(&client, &ticket).await?)
}

/// Inspect an invitation, returning the saved profile if pairing was recovered.
pub async fn inspect_ticket_with_recovery(
    ticket: &str,
) -> anyhow::Result<(IrohTicketInspection, Option<RemoteServerProfile>)> {
    let parsed = parse_ticket(ticket)?;
    let client = native_client().await?;
    if let Some(profile) = finish_interrupted_pairing(&client, &parsed).await? {
        let inspection = IrohTicketInspection {
            server_name: profile.label.clone(),
            endpoint_id: profile.endpoint_id.clone(),
            endpoint_fingerprint: profile.endpoint_fingerprint.clone(),
            purpose: "pair_device".into(),
            expires_at: parsed.expires_at(),
            owner_configured: true,
        };
        return Ok((inspection, Some(profile)));
    }
    let ticket = parse_live_ticket(ticket, unix_timestamp())?;
    let inspection = kanto_iroh_transport::inspection::inspect_ticket(&client, &ticket).await?;
    Ok((inspection, None))
}

/// Claim ownership of a fresh server and pair this device as its administrator.
pub async fn claim_owner(request: ClaimRemoteOwnerRequest) -> anyhow::Result<RemoteServerProfile> {
    let ticket = parse_ticket(&request.ticket)?;
    let device_name = request.device_name;
    let device_name =
        tokio::task::spawn_blocking(move || profile::for_pairing(device_name)).await??;
    let client = native_client().await?;
    if let Some(profile) = finish_interrupted_pairing(&client, &ticket).await? {
        return Ok(profile);
    }
    let ticket = parse_live_ticket(&request.ticket, unix_timestamp())?;
    let mut pending = prepare_pending_profile(ticket.endpoint())?;
    pending.invitation_id = Some(ticket.invitation_id());
    let device_secret = pending.device_secret()?;
    let response = BootstrapRequest::claim_owner(
        &ticket,
        request.username,
        request.password,
        pending.profile.device_id.clone(),
        device_name,
        device_secret,
    );
    let response = client.request(&ticket, response).await?;

    complete_pairing(&client, ticket.endpoint(), pending, device_secret, response).await
}

/// Validate the identity fields used by both enrollment and recovery.
#[derive(PartialEq, Eq)]
struct PairedIdentity {
    user_id: String,
    role: String,
}

impl PairedIdentity {
    fn new(user_id: String, role: String) -> anyhow::Result<Self> {
        anyhow::ensure!(
            valid_paired_principal(&user_id) && matches!(role.as_str(), "admin" | "user"),
            "The server returned an invalid paired identity."
        );
        Ok(Self { user_id, role })
    }
}

async fn complete_pairing(
    client: &BootstrapClient,
    target: &EndpointAddr,
    pending: StoredProfile,
    device_secret: [u8; 32],
    response: BootstrapResponse,
) -> anyhow::Result<RemoteServerProfile> {
    let BootstrapResponse::Claimed {
        server_name,
        endpoint_id,
        device_id,
        user_id,
        role,
    } = response
    else {
        return Err(response_error(response));
    };
    anyhow::ensure!(
        endpoint_id == target.id.to_string(),
        "The connected server identity does not match the selected machine."
    );
    anyhow::ensure!(
        device_id == pending.profile.device_id,
        "The server returned a different device identity."
    );
    let identity = PairedIdentity::new(user_id, role)?;
    let control = client
        .authenticate_endpoint(target.clone(), device_id, device_secret)
        .await?;
    match control {
        ControlResponse::Authenticated {
            endpoint_id: authenticated_endpoint,
            user_id,
            role,
            ..
        } if authenticated_endpoint == endpoint_id => {
            anyhow::ensure!(
                PairedIdentity::new(user_id, role)? == identity,
                "The authenticated server identity did not match the invitation."
            );
        }
        ControlResponse::Error { message, .. } => anyhow::bail!(message),
        _ => anyhow::bail!("The authenticated server identity did not match the invitation."),
    }
    tokio::task::spawn_blocking(move || finish_profile(pending, server_name, identity, None))
        .await?
}

/// Pair with the authenticated runtime on which the user requested the short code.
pub async fn pair_device_with_setup_code(
    source: &impl crate::machines::MachinesConnection,
    code: &str,
    device_name: String,
) -> anyhow::Result<RemoteServerProfile> {
    let offer = source.redeem_setup_pairing_code(code).await?;
    pair_device(&offer.ticket, device_name).await
}

/// Pair an unpaired native device with an independently selected, pinned
/// Iroh endpoint. The code replaces only the invitation secret, not the pin.
pub async fn pair_new_device_with_setup_code(
    routing_address: &str,
    expected_endpoint_id: &str,
    code: &str,
    device_name: String,
) -> anyhow::Result<RemoteServerProfile> {
    let target = kanto_iroh_transport::parse_endpoint(routing_address)?;
    anyhow::ensure!(
        target.id.to_string() == expected_endpoint_id,
        "Machine identity does not match."
    );
    anyhow::ensure!(
        !code.trim().is_empty() && code.len() <= 32,
        "Enter a valid setup code."
    );
    let device_name =
        tokio::task::spawn_blocking(move || profile::for_pairing(device_name)).await??;
    let client = native_client().await?;
    let pending = prepare_pending_profile(&target)?;
    let device_secret = pending.device_secret()?;
    // A lost enrollment reply can be recovered using the persisted pending
    // device proof, never by reusing the code.
    if let Ok(ControlResponse::Authenticated {
        server_name,
        endpoint_id,
        user_id,
        role,
    }) = client
        .authenticate_endpoint(
            target.clone(),
            pending.profile.device_id.clone(),
            device_secret,
        )
        .await
    {
        anyhow::ensure!(
            endpoint_id == expected_endpoint_id && role == "admin",
            "Paired identity does not match."
        );
        let identity = PairedIdentity::new(user_id, role)?;
        return tokio::task::spawn_blocking(move || {
            finish_profile(pending, server_name, identity, None)
        })
        .await?;
    }
    let reply = client
        .request_endpoint(
            target.clone(),
            BootstrapRequest::PairWithSetupCode {
                code: code.to_owned(),
                device_id: pending.profile.device_id.clone(),
                device_name,
                device_secret,
            },
        )
        .await?;
    complete_pairing(&client, &target, pending, device_secret, reply).await
}

/// Join an already-initialized server as an additional device.
pub async fn pair_device(ticket: &str, device_name: String) -> anyhow::Result<RemoteServerProfile> {
    let raw_ticket = ticket;
    let ticket = parse_ticket(ticket)?;
    let device_name =
        tokio::task::spawn_blocking(move || profile::for_pairing(device_name)).await??;
    let client = native_client().await?;
    if let Some(profile) = finish_interrupted_pairing(&client, &ticket).await? {
        return Ok(profile);
    }
    let ticket = parse_live_ticket(raw_ticket, unix_timestamp())?;
    let mut pending = prepare_pending_profile(ticket.endpoint())?;
    pending.invitation_id = Some(ticket.invitation_id());
    let device_secret = pending.device_secret()?;
    let response = BootstrapRequest::PairDevice {
        invitation_id: ticket.invitation_id(),
        invitation_secret: ticket.invitation_secret(),
        device_id: pending.profile.device_id.clone(),
        device_name,
        device_secret,
    };
    let response = client.request(&ticket, response).await?;
    complete_pairing(&client, ticket.endpoint(), pending, device_secret, response).await
}

/// The persisted principal expectation for a paired machine. The device
/// credential is only trusted for this identity; labels and fingerprints are
/// display data, not proof.
pub fn paired_principal(id: &str) -> anyhow::Result<String> {
    let stored = read_profiles()?
        .into_iter()
        .find(|saved| saved.profile.id == id && !saved.pending)
        .ok_or_else(|| anyhow::anyhow!("That machine is not paired."))?;
    anyhow::ensure!(
        valid_paired_principal(&stored.profile.user_id),
        "the paired machine has no authenticated principal yet"
    );
    Ok(stored.profile.user_id)
}

/// Open a connection to a saved machine using its stored device credential.
pub async fn connect(id: &str) -> anyhow::Result<IrohConnection> {
    let connection = saved_connection(id)?;
    native_client().await?;
    Ok(connection)
}

/// No active pairing exists for the selected machine.
#[derive(Debug)]
pub struct MachineNotPaired;

impl std::fmt::Display for MachineNotPaired {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("That machine is not paired.")
    }
}

impl std::error::Error for MachineNotPaired {}

/// Local pairing lookup only. The first authenticated request binds the shared
/// endpoint, so opening the cached application never waits for network startup.
pub fn saved_connection(id: &str) -> anyhow::Result<IrohConnection> {
    let stored = read_profiles()?
        .into_iter()
        .find(|saved| saved.profile.id == id && !saved.pending)
        .ok_or(MachineNotPaired)?;
    let address = stored.routing_address()?;
    let device_secret = stored.device_secret()?;
    Ok(IrohConnection::saved(
        stored.profile.id,
        address,
        ControlRequest {
            protocol_version: PROTOCOL_VERSION,
            device_id: stored.profile.device_id,
            device_secret,
        },
        stored.profile.user_id,
    ))
}

/// Finish only the registry record whose credential the exchange used.
fn finish_profile(
    proof: StoredProfile,
    label: String,
    identity: PairedIdentity,
    recovered_route: Option<String>,
) -> anyhow::Result<RemoteServerProfile> {
    let lock = lock_profiles()?;
    let mut stored = read_profiles()?;
    let index = stored.iter().position(|saved| {
        saved.profile.id == proof.profile.id
            && saved.profile.endpoint_id == proof.profile.endpoint_id
            && saved.profile.device_id == proof.profile.device_id
            && saved.device_secret == proof.device_secret
    });
    let index = index.ok_or_else(|| anyhow::anyhow!("The saved pairing changed."))?;
    if !stored[index].pending {
        anyhow::ensure!(
            stored[index].profile.user_id == identity.user_id,
            "The authenticated principal does not match the saved pairing."
        );
        // Device authentication verifies the peer, not the freshness of the routing hints.
        if let Some(route) = recovered_route {
            if stored[index].routing_address().is_err() {
                stored[index].endpoint_ticket = route;
                write_profiles(&stored)?;
            }
        }
        let mut profile = stored.swap_remove(index).profile;
        profile.endpoint_fingerprint = saved_fingerprint(&profile.endpoint_id);
        drop(lock);
        profile::pairing_changed();
        return Ok(profile);
    }
    anyhow::ensure!(proof.pending, "The saved pairing changed.");
    let mut completed = stored.remove(index);
    stored.retain(|saved| saved.profile.endpoint_id != completed.profile.endpoint_id);
    if let Some(route) = recovered_route {
        // Keep a valid route another exchange published while this one was authenticating.
        if completed.endpoint_ticket == proof.endpoint_ticket
            || completed.routing_address().is_err()
        {
            completed.endpoint_ticket = route;
        }
    }
    completed.profile.label = label;
    completed.profile.endpoint_fingerprint = saved_fingerprint(&completed.profile.endpoint_id);
    completed.profile.user_id = identity.user_id;
    completed.profile.role = identity.role;
    completed.invitation_id = proof.invitation_id;
    completed.pending = false;
    completed.default = stored.iter().all(|saved| saved.pending || !saved.default);
    let profile = completed.profile.clone();
    stored.push(completed);
    write_profiles(&stored)?;
    drop(lock);
    profile::pairing_changed();
    Ok(profile)
}

pub(crate) async fn native_client() -> anyhow::Result<BootstrapClient> {
    CLIENT
        .get_or_try_init(|| async {
            let directory = data_dir()?;
            let secret = tokio::task::spawn_blocking(move || {
                protect_client_directory(&directory)?;
                load_or_create_secret(&directory.join(CLIENT_SECRET_FILE))
            })
            .await??;
            BootstrapClient::bind(secret, NetworkMode::N0).await
        })
        .await
        .cloned()
}

async fn finish_interrupted_pairing(
    client: &BootstrapClient,
    ticket: &KantoTicket,
) -> anyhow::Result<Option<RemoteServerProfile>> {
    let Some((mut proof, label, identity)) = interrupted_pairing(client, ticket).await? else {
        return Ok(None);
    };
    let route = ticket.endpoint_routing_ticket();
    proof.invitation_id = Some(ticket.invitation_id());
    tokio::task::spawn_blocking(move || {
        finish_profile(proof, label, identity, Some(route)).map(Some)
    })
    .await?
}

async fn interrupted_pairing(
    client: &BootstrapClient,
    ticket: &KantoTicket,
) -> anyhow::Result<Option<(StoredProfile, String, PairedIdentity)>> {
    let endpoint_id = ticket.endpoint_id().to_string();
    let invitation_id = Some(ticket.invitation_id());
    let saved = read_profiles()?.into_iter().find(|saved| {
        saved.profile.endpoint_id == endpoint_id
            && (saved.pending || saved.invitation_id == invitation_id)
    });
    let Some(saved) = saved else {
        return Ok(None);
    };
    let device_secret = saved.device_secret()?;
    let control = client
        .authenticate(ticket, saved.profile.device_id.clone(), device_secret)
        .await;
    let Ok(ControlResponse::Authenticated {
        server_name,
        endpoint_id: authenticated_endpoint,
        user_id,
        role,
    }) = control
    else {
        return Ok(None);
    };
    anyhow::ensure!(
        authenticated_endpoint == endpoint_id,
        "the connected server identity does not match the saved machine"
    );
    let identity = PairedIdentity::new(user_id, role)?;
    Ok(Some((saved, server_name, identity)))
}

fn prepare_pending_profile(target: &EndpointAddr) -> anyhow::Result<StoredProfile> {
    let endpoint_id = target.id.to_string();
    let route = kanto_iroh_transport::encode_endpoint(target.clone());
    let _lock = lock_profiles()?;
    let mut stored = read_profiles()?;
    if let Some(saved) = stored
        .iter_mut()
        .find(|saved| saved.pending && saved.profile.endpoint_id == endpoint_id)
    {
        if saved.endpoint_ticket != route {
            saved.endpoint_ticket = route;
            let pending = saved.clone();
            write_profiles(&stored)?;
            return Ok(pending);
        }
        return Ok(saved.clone());
    }

    let mut device_secret = [0_u8; 32];
    rand::rng().fill_bytes(&mut device_secret);
    let pending = StoredProfile {
        profile: RemoteServerProfile {
            id: random_id("srv"),
            label: "Pending server".into(),
            endpoint_fingerprint: fingerprint(&endpoint_id),
            endpoint_id,
            device_id: random_id("dev"),
            user_id: String::new(),
            role: String::new(),
        },
        endpoint_ticket: route,
        invitation_id: None,
        device_secret: encode(&device_secret),
        pending: true,
        default: false,
    };
    stored.push(pending.clone());
    write_profiles(&stored)?;
    Ok(pending)
}

pub(crate) fn read_profiles() -> anyhow::Result<Vec<StoredProfile>> {
    let path = data_dir()?.join(CLIENT_PROFILES_FILE);
    match std::fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

/// Hold this from the read a registry change builds on until its
/// [`write_profiles`] returns, so concurrent writers (threads or processes)
/// apply their changes one after another. Readers need no lock: every write
/// replaces the file whole.
fn protect_client_directory(path: &std::path::Path) -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    kanto_platform::installation::Directory::open(path)?;
    #[cfg(not(target_os = "linux"))]
    std::fs::create_dir_all(path)?;
    Ok(())
}

fn lock_profiles() -> anyhow::Result<kanto_platform::private_file::PrivateLock> {
    let data_dir = data_dir()?;
    protect_client_directory(&data_dir)?;
    Ok(lock_private(&data_dir.join(CLIENT_PROFILES_LOCK_FILE))?)
}

fn write_profiles(profiles: &[StoredProfile]) -> anyhow::Result<()> {
    let data_dir = data_dir()?;
    protect_client_directory(&data_dir)?;
    write_private(
        &data_dir.join(CLIENT_PROFILES_FILE),
        &serde_json::to_vec_pretty(profiles)?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Barrier, Mutex, MutexGuard};

    fn profile(id: &str) -> RemoteServerProfile {
        RemoteServerProfile {
            id: id.into(),
            label: id.into(),
            endpoint_id: format!("ep-{id}"),
            endpoint_fingerprint: "ep…".into(),
            device_id: format!("dev-{id}"),
            user_id: "usr".into(),
            role: "admin".into(),
        }
    }

    fn pair(id: &str) {
        let mut proof = StoredProfile {
            profile: profile(id),
            endpoint_ticket: format!("ticket-{id}"),
            invitation_id: None,
            device_secret: encode(&[1_u8; 32]),
            pending: true,
            default: false,
        };
        let identity = PairedIdentity::new(
            std::mem::take(&mut proof.profile.user_id),
            std::mem::take(&mut proof.profile.role),
        )
        .unwrap();
        {
            let _lock = lock_profiles().unwrap();
            let mut stored = read_profiles().unwrap();
            stored.push(proof.clone());
            write_profiles(&stored).unwrap();
        }
        finish_profile(proof, id.into(), identity, None).expect("pair");
    }

    #[test]
    fn saved_routing_address_must_match_the_paired_endpoint() {
        let expected = kanto_iroh_transport::SecretKey::generate().public();
        let other = kanto_iroh_transport::SecretKey::generate().public();
        let mut stored = StoredProfile {
            profile: profile("machine"),
            endpoint_ticket: kanto_iroh_transport::encode_endpoint(
                kanto_iroh_transport::EndpointAddr::new(other),
            ),
            invitation_id: None,
            device_secret: encode(&[1_u8; 32]),
            pending: false,
            default: true,
        };
        stored.profile.endpoint_id = expected.to_string();
        assert!(stored.routing_address().is_err());
        stored.endpoint_ticket = kanto_iroh_transport::encode_endpoint(
            kanto_iroh_transport::EndpointAddr::new(expected),
        );
        assert_eq!(stored.routing_address().unwrap().id, expected);
    }

    /// A fresh client directory selected through the process-wide environment, so
    /// the tests that use one take turns.
    struct ClientDir {
        path: PathBuf,
        _turn: MutexGuard<'static, ()>,
    }
    impl ClientDir {
        fn new(name: &str) -> Self {
            static TURNS: Mutex<()> = Mutex::new(());
            let turn = TURNS.lock().unwrap_or_else(|held| held.into_inner());
            let path = std::env::temp_dir().join(format!("kanto-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("temp dir");
            std::env::set_var("KANTO_CLIENT_DIR", &path);
            Self { path, _turn: turn }
        }
    }
    impl Drop for ClientDir {
        fn drop(&mut self) {
            std::env::remove_var("KANTO_CLIENT_DIR");
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn registry_tracks_the_default_and_forgets_machines() {
        let _client_dir = ClientDir::new("registry");

        pair("one");
        pair("two");

        let machines = list_machines().expect("machines");
        assert_eq!(machines.len(), 2);
        assert!(machines
            .iter()
            .any(|m| m.profile.id == "one" && m.is_default));
        assert!(machines
            .iter()
            .any(|m| m.profile.id == "two" && !m.is_default));

        clear_default().expect("clear default");
        assert!(default_machine().expect("default").is_none());

        set_default("two").expect("set default");
        assert_eq!(
            default_machine().expect("default").unwrap().profile.id,
            "two"
        );
        assert_eq!(paired_principal("two").expect("principal"), "usr");
        assert!(paired_principal("missing").is_err());

        forget("two").expect("forget");
        assert_eq!(list_machines().expect("machines").len(), 1);
        assert!(forget("two").is_err());
    }

    #[test]
    fn damaged_endpoint_id_stays_listed_and_can_be_forgotten() {
        let _client_dir = ClientDir::new("damaged-endpoint");
        pair("broken");
        let mut rows = read_profiles().unwrap();
        rows[0].profile.endpoint_id = "éééééx".into();
        write_profiles(&rows).unwrap();

        let machines = list_machines().unwrap();
        assert_eq!(machines.len(), 1);
        assert_eq!(machines[0].profile.endpoint_fingerprint, "Unknown");
        forget(&machines[0].profile.id).unwrap();
        assert!(list_machines().unwrap().is_empty());
    }

    #[test]
    fn malformed_registry_is_not_treated_as_empty_or_replaced() {
        let client_dir = ClientDir::new("malformed-registry");
        let path = client_dir.path.join(CLIENT_PROFILES_FILE);
        assert!(list_machines().unwrap().is_empty());
        std::fs::write(&path, b"[").unwrap();
        assert!(list_machines().is_err());
        assert!(set_default("missing").is_err());
        assert_eq!(std::fs::read(path).unwrap(), b"[");
    }

    #[test]
    fn concurrent_registry_changes_all_survive() {
        const WRITERS: usize = 8;
        let _client_dir = ClientDir::new("registry-race");
        let start = Barrier::new(WRITERS);
        std::thread::scope(|scope| {
            for writer in 0..WRITERS {
                let start = &start;
                scope.spawn(move || {
                    start.wait();
                    pair(&format!("machine-{writer}"));
                });
            }
        });
        let machines = list_machines().expect("machines");
        assert_eq!(machines.len(), WRITERS, "every pairing is kept");
        assert_eq!(
            machines.iter().filter(|machine| machine.is_default).count(),
            1,
            "exactly one machine is the default"
        );

        // Different kinds of change interleave too: half the machines are
        // forgotten while as many new ones pair.
        let start = Barrier::new(WRITERS);
        std::thread::scope(|scope| {
            for writer in 0..WRITERS / 2 {
                let start = &start;
                scope.spawn(move || {
                    start.wait();
                    forget(&format!("machine-{writer}")).expect("forget");
                });
                scope.spawn(move || {
                    start.wait();
                    pair(&format!("new-{writer}"));
                });
            }
        });
        let mut ids: Vec<String> = list_machines()
            .expect("machines")
            .into_iter()
            .map(|machine| machine.profile.id)
            .collect();
        ids.sort();
        let mut expected: Vec<String> = (WRITERS / 2..WRITERS)
            .map(|writer| format!("machine-{writer}"))
            .chain((0..WRITERS / 2).map(|writer| format!("new-{writer}")))
            .collect();
        expected.sort();
        assert_eq!(ids, expected, "no change overwrote another");
    }
}
