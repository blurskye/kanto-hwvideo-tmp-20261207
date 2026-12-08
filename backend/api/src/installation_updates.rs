//! Exposes installed-build metadata, licences and authenticated update requests.
//! `preview_update`, `apply_update` and
//! `update_status` use the update owner supplied in `InstallationIngress`.
//! It does not choose installation commands or restart the daemon itself;
//! the runtime update owner and the daemon's installation driver perform those operations.
#[cfg(feature = "server")]
use crate::auth::http::{ContinuationAuthority, HttpState};
use dioxus::prelude::*;
#[cfg(feature = "server")]
use dioxus::server::axum::Extension;
use kanto_contracts::update_metadata::*;
#[cfg(feature = "server")]
use kanto_runtime::{
    identity::Principal, installation_updates::InstallationUpdates, projects::effect::LiveAuthority,
};
#[cfg(feature = "server")]
#[derive(Clone)]
pub struct InstallationIngress {
    pub owner: InstallationUpdates,
    /// Daemon's current non-mutating custody preflight. The concrete driver must
    /// also acquire exclusive custody spanning its last physical mutation.
    pub custody: LiveAuthority,
}
#[post("/api/settings/updates/metadata", principal:Extension<Principal>, state:Extension<HttpState>, installation:Option<Extension<InstallationIngress>>)]
pub async fn installed_metadata() -> Result<InstallationMetadata, ServerFnError> {
    #[cfg(feature = "server")]
    {
        match installation {
            Some(Extension(installation)) => {
                installation.owner.metadata(&principal).await.map_err(error)
            }
            None => {
                authorize_metadata(&principal)?;
                Ok(manual_metadata(state.runtime_id.clone()))
            }
        }
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated authenticated transport")
}
#[post("/api/settings/updates/licences", principal:Extension<Principal>, installation:Option<Extension<InstallationIngress>>)]
pub async fn installed_licences() -> Result<InstalledLicences, ServerFnError> {
    #[cfg(feature = "server")]
    {
        installed(installation)?
            .owner
            .licences(&principal)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated authenticated transport")
}
#[post("/api/settings/updates/check", principal:Extension<Principal>, state:Extension<HttpState>, installation:Option<Extension<InstallationIngress>>)]
pub async fn check_update(expected_revision: u64) -> Result<UpdateCheck, ServerFnError> {
    #[cfg(feature = "server")]
    {
        match installation {
            Some(Extension(installation)) => installation
                .owner
                .check(&principal, expected_revision)
                .await
                .map_err(error),
            None => {
                authorize_metadata(&principal)?;
                let metadata = manual_metadata(state.runtime_id.clone());
                if expected_revision != metadata.revision {
                    return Err(error(anyhow::anyhow!("Installed revision changed")));
                }
                Ok(UpdateCheck::Unavailable {
                    reason: MANUAL_REASON.into(),
                })
            }
        }
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = expected_revision;
        unreachable!("generated authenticated transport")
    }
}
#[post("/api/settings/updates/preview", principal:Extension<Principal>, continuation:Extension<ContinuationAuthority>, installation:Option<Extension<InstallationIngress>>)]
pub async fn preview_update(
    expected_revision: u64,
    candidate_id: String,
) -> Result<UpdatePreview, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let installation = installed(installation)?;
        let current = live(continuation.0, installation.custody.clone());
        installation
            .owner
            .preview(&principal, expected_revision, candidate_id, current)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = (expected_revision, candidate_id);
        unreachable!("generated authenticated transport")
    }
}
#[post("/api/settings/updates/apply", principal:Extension<Principal>, continuation:Extension<ContinuationAuthority>, installation:Option<Extension<InstallationIngress>>)]
pub async fn apply_update(request: ApplyUpdate) -> Result<UpdateOutcome, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let installation = installed(installation)?;
        let current = live(continuation.0, installation.custody.clone());
        installation
            .owner
            .apply(&principal, request, current)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated authenticated transport")
    }
}
#[post("/api/settings/updates/status", principal:Extension<Principal>, installation:Option<Extension<InstallationIngress>>)]
pub async fn update_status(operation_id: String) -> Result<UpdateOutcome, ServerFnError> {
    #[cfg(feature = "server")]
    {
        installed(installation)?
            .owner
            .status(&principal, operation_id)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = operation_id;
        unreachable!("generated authenticated transport")
    }
}
#[cfg(feature = "server")]
const MANUAL_REASON: &str = "This installation does not provide automatic updates.";

#[cfg(feature = "server")]
fn manual_metadata(runtime_id: String) -> InstallationMetadata {
    InstallationMetadata {
        runtime_id,
        revision: 0,
        daemon: InstalledBuild {
            version: env!("CARGO_PKG_VERSION").into(),
            build_id: "unknown".into(),
            source_revision: "unknown".into(),
            target: format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS),
            installed_at: None,
        },
        update_support: UpdateSupport::Manual {
            reason: MANUAL_REASON.into(),
        },
    }
}

#[cfg(all(test, feature = "server"))]
#[test]
fn manual_install_reports_build_metadata_without_update_ingress() {
    let metadata = manual_metadata("capture-daemon".into());
    assert_eq!(metadata.runtime_id, "capture-daemon");
    assert!(metadata.daemon.valid());
    assert_eq!(
        metadata.update_support,
        UpdateSupport::Manual {
            reason: MANUAL_REASON.into(),
        }
    );
}

#[cfg(feature = "server")]
fn authorize_metadata(principal: &Principal) -> Result<(), ServerFnError> {
    if principal.is_admin() {
        Ok(())
    } else {
        Err(ServerFnError::ServerError {
            code: 403,
            message: "Installation metadata requires an administrator.".into(),
            details: None,
        })
    }
}

#[cfg(feature = "server")]
fn installed(
    installation: Option<Extension<InstallationIngress>>,
) -> Result<InstallationIngress, ServerFnError> {
    installation
        .map(|v| v.0)
        .ok_or_else(|| ServerFnError::ServerError {
            code: 503,
            message: "Updates aren't available for this install.".into(),
            details: None,
        })
}
#[cfg(feature = "server")]
fn live(caller: ContinuationAuthority, custody: LiveAuthority) -> LiveAuthority {
    std::sync::Arc::new(move || {
        let caller = caller.clone();
        let custody = custody.clone();
        Box::pin(async move {
            caller.revalidate().await?;
            custody().await
        })
    })
}
#[cfg(feature = "server")]
fn error(_: anyhow::Error) -> ServerFnError {
    ServerFnError::ServerError {
        code: 409,
        message: "Couldn't confirm the update. Check the update status before trying again.".into(),
        details: None,
    }
}
