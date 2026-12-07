use crate::{identity::caller::AuthenticatedCaller, storage::db::queries::device_profiles};
use kanto_contracts::{
    device_profile::{valid_browser_device_key, BrowserDeviceProfile, SaveBrowserDeviceProfile},
    machines::parse_device_name,
};

#[derive(Debug)]
pub enum Failure {
    Invalid,
    Conflict,
    BrowserSessionRequired,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Invalid => "Use a valid browser device name and picture.",
            Self::Conflict => "Device profile changed. Reload before saving.",
            Self::BrowserSessionRequired => "A browser sign-in is required.",
        })
    }
}

impl std::error::Error for Failure {}

fn check(caller: &AuthenticatedCaller, key: &str) -> anyhow::Result<()> {
    anyhow::ensure!(!caller.is_paired_device(), Failure::BrowserSessionRequired);
    anyhow::ensure!(valid_browser_device_key(key), Failure::Invalid);
    Ok(())
}

pub async fn read(caller: &AuthenticatedCaller, key: &str) -> anyhow::Result<BrowserDeviceProfile> {
    check(caller, key)?;
    let mut tx = caller.resources().store.database.transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    device_profiles::read_in(&mut tx, caller.principal().user_id(), key).await
}

pub async fn save(
    caller: &AuthenticatedCaller,
    mut request: SaveBrowserDeviceProfile,
) -> anyhow::Result<BrowserDeviceProfile> {
    check(caller, &request.device_key)?;
    anyhow::ensure!(
        (0..i64::MAX).contains(&request.expected_revision),
        Failure::Invalid
    );
    request.name = parse_device_name(&request.name)
        .ok_or(Failure::Invalid)?
        .into();
    if let Some(picture) = request.picture.as_deref() {
        kanto_platform::avatar::validate_saved(picture).map_err(|_| Failure::Invalid)?;
    }
    let mut tx = caller
        .resources()
        .store
        .database
        .write_transaction()
        .await?;
    caller.verify_in_transaction(&mut tx).await?;
    let saved = device_profiles::save_in(&mut tx, caller.principal().user_id(), request)
        .await?
        .ok_or(Failure::Conflict)?;
    tx.commit().await?;
    Ok(saved)
}
