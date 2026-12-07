//! The General & profile page's calls: this phone's name and picture, the
//! account a paired machine reports for this phone's session, and the owner
//! password.

use crate::api::{AccountStatus, DeviceProfileInfo};
use crate::machines::{self, describe};
use kanto_client::{
    connection::ClientError,
    identity::IdentityConnection,
    machines_client::profile::{self, DeviceProfile},
};
use kanto_frontend_shared::presentation::owner_password::{
    check_new_password, save_failure_message, SaveFailure, UNREADABLE,
};

/// A saved picture that no longer reads is left out, so the name still shows.
pub(crate) fn device_profile() -> Result<Option<DeviceProfileInfo>, String> {
    let saved = profile::load_for_edit().map_err(describe)?;
    Ok(saved.map(info))
}

/// Saves this phone's name and picture. The picture stays on this phone; the
/// name goes to paired machines, and the ones that have not received it yet are
/// counted as pending while the client delivers it in the background.
pub(crate) fn save_device_profile(
    name: String,
    avatar: Option<String>,
) -> Result<DeviceProfileInfo, String> {
    let expected = profile::load_for_edit().map_err(describe)?;
    let shown = expected.as_ref().and_then(DeviceProfile::display_avatar);
    // An unchanged picture is left alone, so a name edit never rewrites it.
    let avatar = (avatar.as_deref() != shown).then_some(avatar);
    let saved = profile::save_edits(expected.as_ref(), Some(name), avatar).map_err(describe)?;
    Ok(info(saved))
}

/// A failed read gives the password section's words, because that is where the
/// status is shown.
pub(crate) async fn account_status(machine_id: String) -> Result<AccountStatus, String> {
    let connection = machines::connection(&machine_id).map_err(|_| UNREADABLE.to_owned())?;
    let status = connection
        .auth_status()
        .await
        .map_err(|_| UNREADABLE.to_owned())?;
    Ok(AccountStatus {
        username: status.username,
        has_password: status.has_password,
    })
}

/// Sets the owner password. The rules and the refusal words are the shared ones
/// the graphical settings page uses.
pub(crate) async fn save_owner_password(
    machine_id: String,
    current_password: Option<String>,
    password: String,
    repeat: String,
) -> Result<(), String> {
    check_new_password(&password, &repeat).map_err(|message| format!("password: {message}"))?;
    let connection = machines::connection(&machine_id)?;
    connection
        .set_password(password, current_password)
        .await
        .map_err(|error| match save_failure(&error) {
            SaveFailure::Other => save_failure_message(SaveFailure::Other).to_owned(),
            failure => format!("password: {}", save_failure_message(failure)),
        })
}

fn save_failure(error: &ClientError) -> SaveFailure {
    match error {
        ClientError::Unauthorized => SaveFailure::WrongCurrent,
        ClientError::Rejected(429) => SaveFailure::TooManyAttempts,
        ClientError::Forbidden => SaveFailure::NotOwner,
        _ => SaveFailure::Other,
    }
}

fn info(profile: DeviceProfile) -> DeviceProfileInfo {
    DeviceProfileInfo {
        avatar: profile.display_avatar().map(str::to_owned),
        pending: u32::try_from(profile.pending.len()).unwrap_or(u32::MAX),
        name: profile.name,
    }
}
