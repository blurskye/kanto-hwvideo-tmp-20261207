//! Owns authorized update checks, previews and saved update-operation status.
//! `InstallationUpdates::metadata`, `check`, `preview`, `apply` and `status` are
//! the main entry points.
//! It does not choose shell commands or install artifacts itself; the daemon
//! supplies an `InstallationDriver` to perform and observe installation changes.
use crate::{
    identity::Principal,
    projects::effect::LiveAuthority,
    storage::db::{queries::installation_updates as queries, Database},
};
use kanto_contracts::update_metadata::*;
use std::{future::Future, pin::Pin, sync::Arc};
type Result<T> = anyhow::Result<T>;
pub type InstallationFuture<T> = Pin<Box<dyn Future<Output = Result<T>> + Send>>;
/// Supplied only by the trusted packaging/daemon composition. Implementations
/// verify provenance and exact candidates, hold installation custody, call the
/// live gate at their last physical mutation and never return Applied merely
/// because a file was copied or a restart requested.
pub trait InstallationDriver: Send + Sync {
    fn metadata(&self) -> InstallationFuture<InstallationMetadata>;
    fn check(&self) -> InstallationFuture<UpdateCheck>;
    fn impact(&self, candidate: String) -> InstallationFuture<RestartImpact>;
    fn activate(&self, candidate: String, current: LiveAuthority) -> InstallationFuture<()>;
    /// Read/reconcile only. None means activation/restart is not proven.
    fn observe(&self, candidate: String) -> InstallationFuture<Option<InstalledBuild>>;
    fn licences(&self) -> InstallationFuture<InstalledLicences>;
}
#[derive(Clone)]
pub struct InstallationUpdates {
    database: Database,
    driver: Arc<dyn InstallationDriver>,
    serial: Arc<tokio::sync::Mutex<()>>,
}
impl InstallationUpdates {
    pub fn new(database: Database, driver: Arc<dyn InstallationDriver>) -> Self {
        Self {
            database,
            driver,
            serial: Arc::new(tokio::sync::Mutex::new(())),
        }
    }
    async fn authorize(&self, principal: &Principal) -> Result<()> {
        let mut tx = self.database.transaction().await?;
        queries::authorize(&mut tx, principal.user_id()).await
    }
    pub async fn metadata(&self, principal: &Principal) -> Result<InstallationMetadata> {
        self.authorize(principal).await?;
        let view = self.driver.metadata().await?;
        anyhow::ensure!(
            view.daemon.valid()
                && valid_update_id(&view.runtime_id)
                && view.revision <= i64::MAX as u64,
            "Installed provenance is unavailable."
        );
        Ok(view)
    }
    pub async fn licences(&self, principal: &Principal) -> Result<InstalledLicences> {
        let metadata = self.metadata(principal).await?;
        let notices = self.driver.licences().await?;
        anyhow::ensure!(
            notices.valid() && notices.build_id == metadata.daemon.build_id,
            "Installed licence provenance could not be confirmed."
        );
        Ok(notices)
    }
    pub async fn check(&self, principal: &Principal, revision: u64) -> Result<UpdateCheck> {
        let metadata = self.metadata(principal).await?;
        anyhow::ensure!(metadata.revision == revision, "Installed revision changed.");
        match metadata.update_support {
            UpdateSupport::Manual { reason } => Ok(UpdateCheck::Unavailable { reason }),
            UpdateSupport::InstallationOwner { .. } => self.driver.check().await,
        }
    }
    pub async fn preview(
        &self,
        principal: &Principal,
        revision: u64,
        candidate: String,
        current: LiveAuthority,
    ) -> Result<UpdatePreview> {
        anyhow::ensure!(valid_update_id(&candidate), "Invalid candidate.");
        let _serial = self.serial.lock().await;
        let metadata = self.metadata(principal).await?;
        anyhow::ensure!(metadata.revision == revision, "Installed revision changed.");
        let verified = match self.check(principal, revision).await? {
            UpdateCheck::Available {
                candidate_id,
                candidate: build,
                ..
            } if candidate_id == candidate
                && build.valid()
                && build.target == metadata.daemon.target =>
            {
                build
            }
            _ => anyhow::bail!("Candidate is not currently verified."),
        };
        let capture = queries::Capture {
            runtime_id: metadata.runtime_id,
            installed: metadata.daemon,
            candidate: verified,
        };
        let impact = self.driver.impact(candidate.clone()).await?;
        let blocked_reason=current().await.err().map(|_|"Active work, installation custody or current authority blocks activation. No work or retained edit was stopped.".into());
        let preview = UpdatePreview {
            expected_revision: revision,
            candidate_id: candidate,
            preview_id: uuid::Uuid::new_v4().to_string(),
            impact,
            can_apply: blocked_reason.is_none(),
            blocked_reason,
        };
        let mut tx = self.database.write_transaction().await?;
        queries::authorize(&mut tx, principal.user_id()).await?;
        queries::save_preview(&mut tx, principal.user_id(), &preview, &capture).await?;
        tx.commit().await?;
        Ok(preview)
    }
    pub async fn apply(
        &self,
        principal: &Principal,
        request: ApplyUpdate,
        current: LiveAuthority,
    ) -> Result<UpdateOutcome> {
        anyhow::ensure!(
            [
                &request.operation_id,
                &request.preview_id,
                &request.candidate_id
            ]
            .iter()
            .all(|s| valid_update_id(s))
                && request.expected_revision <= i64::MAX as u64,
            "Invalid update intent."
        );
        let _serial = self.serial.lock().await;
        let mut tx = self.database.write_transaction().await?;
        queries::authorize(&mut tx, principal.user_id()).await?;
        if let Some(old) =
            queries::operation(&mut tx, principal.user_id(), &request.operation_id).await?
        {
            anyhow::ensure!(
                old.request == request,
                "Update identity is already bound to another intent."
            );
            tx.rollback().await?;
            return self.recover_undispatched(principal, old).await;
        }
        let (preview, capture) =
            queries::preview(&mut tx, principal.user_id(), &request.preview_id)
                .await?
                .ok_or_else(|| anyhow::anyhow!("Update preview is unavailable."))?;
        anyhow::ensure!(
            preview.can_apply
                && preview.expected_revision == request.expected_revision
                && preview.candidate_id == request.candidate_id,
            "Preview does not authorize this intent."
        );
        let accepted = UpdateOutcome::Accepted {
            operation_id: request.operation_id.clone(),
        };
        anyhow::ensure!(
            queries::accept(&mut tx, principal.user_id(), &request, &capture, &accepted).await?,
            "Update operation identity is unavailable."
        );
        // The client retains this ID before applying. Save it before driver
        // waits so a lost reply during preflight can still be reconciled.
        tx.commit().await?;
        let eligible = self.metadata(principal).await.is_ok_and(|metadata| {
            metadata.revision == request.expected_revision
                && metadata.runtime_id == capture.runtime_id
                && metadata.daemon == capture.installed
                && matches!(
                    metadata.update_support,
                    UpdateSupport::InstallationOwner { .. }
                )
        }) && matches!(
            self.driver.check().await,
            Ok(UpdateCheck::Available { candidate_id, candidate, .. })
                if candidate_id == request.candidate_id && candidate == capture.candidate
        ) && current().await.is_ok();
        if !eligible {
            let blocked = UpdateOutcome::Blocked {
                operation_id: request.operation_id.clone(),
                reason: "Installed revision, verified artifact, current authority or resource custody changed. No update was dispatched.".into(),
            };
            self.settle(principal, &request.operation_id, &blocked)
                .await?;
            return Ok(blocked);
        }
        let mut tx = self.database.write_transaction().await?;
        queries::authorize(&mut tx, principal.user_id()).await?;
        anyhow::ensure!(
            queries::dispatch(&mut tx, principal.user_id(), &request.operation_id).await?,
            "Update already dispatched."
        );
        tx.commit().await?;
        let database = self.database.clone();
        let principal_id = principal.user_id().to_owned();
        let caller = current.clone();
        let driver = self.driver.clone();
        let captured = capture.clone();
        let expected_revision = request.expected_revision;
        let candidate_id = request.candidate_id.clone();
        let late: LiveAuthority = Arc::new(move || {
            let database = database.clone();
            let principal = principal_id.clone();
            let caller = caller.clone();
            let driver = driver.clone();
            let captured = captured.clone();
            let candidate_id = candidate_id.clone();
            Box::pin(async move {
                let metadata = driver.metadata().await?;
                anyhow::ensure!(
                    metadata.runtime_id == captured.runtime_id
                        && metadata.revision == expected_revision
                        && metadata.daemon == captured.installed
                        && matches!(
                            metadata.update_support,
                            UpdateSupport::InstallationOwner { .. }
                        ),
                    "Installation changed before activation."
                );
                anyhow::ensure!(
                    matches!(driver.check().await?,UpdateCheck::Available {candidate_id:id,candidate,..} if id==candidate_id && candidate==captured.candidate),
                    "Verified artifact changed before activation."
                );
                caller().await?;
                let mut tx = database.transaction().await?;
                queries::authorize(&mut tx, &principal).await
            })
        });
        // Driver failure can follow an atomic external activation. Leave Unknown;
        // status observes the same candidate, NEVER activates a second time.
        if self
            .driver
            .activate(request.candidate_id.clone(), late)
            .await
            .is_err()
        {
            return Ok(UpdateOutcome::Unknown {
                operation_id: request.operation_id,
            });
        }
        let outcome = match self.driver.observe(request.candidate_id).await? {
            Some(installed)
                if installed.valid()
                    && installed.build_id == capture.candidate.build_id
                    && installed.source_revision == capture.candidate.source_revision
                    && installed.target == capture.candidate.target
                    && installed.version == capture.candidate.version =>
            {
                UpdateOutcome::Applied {
                    operation_id: request.operation_id.clone(),
                    installed,
                }
            }
            _ => UpdateOutcome::Accepted {
                operation_id: request.operation_id.clone(),
            },
        };
        self.settle(principal, &request.operation_id, &outcome)
            .await?;
        Ok(outcome)
    }
    async fn settle(&self, principal: &Principal, id: &str, outcome: &UpdateOutcome) -> Result<()> {
        let mut tx = self.database.write_transaction().await?;
        queries::settle(&mut tx, principal.user_id(), id, outcome).await?;
        tx.commit().await
    }
    // Caller holds the serial lock, so no apply waiter can still dispatch this row.
    async fn recover_undispatched(
        &self,
        principal: &Principal,
        operation: queries::Operation,
    ) -> Result<UpdateOutcome> {
        if operation.dispatched || !matches!(operation.outcome, UpdateOutcome::Accepted { .. }) {
            return Ok(operation.outcome);
        }
        let id = operation.request.operation_id;
        let blocked = UpdateOutcome::Blocked {
            operation_id: id.clone(),
            reason: "Update was interrupted before dispatch.".into(),
        };
        self.settle(principal, &id, &blocked).await?;
        Ok(blocked)
    }

    pub async fn status(&self, principal: &Principal, id: String) -> Result<UpdateOutcome> {
        anyhow::ensure!(valid_update_id(&id), "Invalid update operation.");
        let _serial = self.serial.lock().await;
        let mut tx = self.database.transaction().await?;
        queries::authorize(&mut tx, principal.user_id()).await?;
        let operation = queries::operation(&mut tx, principal.user_id(), &id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Update operation is not owned by this principal."))?;
        tx.rollback().await?;
        if operation.dispatched
            && !matches!(
                operation.outcome,
                UpdateOutcome::Applied { .. } | UpdateOutcome::Blocked { .. }
            )
        {
            anyhow::ensure!(
                self.metadata(principal).await?.runtime_id == operation.capture.runtime_id,
                "Operation belongs to another installed runtime."
            );
            if let Some(installed) = self.driver.observe(operation.request.candidate_id).await? {
                anyhow::ensure!(
                    installed.valid()
                        && installed.build_id == operation.capture.candidate.build_id
                        && installed.source_revision == operation.capture.candidate.source_revision
                        && installed.target == operation.capture.candidate.target
                        && installed.version == operation.capture.candidate.version,
                    "Observed provenance does not match the accepted artifact."
                );
                let result = UpdateOutcome::Applied {
                    operation_id: id.clone(),
                    installed,
                };
                self.settle(principal, &id, &result).await?;
                return Ok(result);
            }
            return Ok(UpdateOutcome::Unknown { operation_id: id });
        }
        self.recover_undispatched(principal, operation).await
    }
}
#[cfg(test)]
mod tests;
