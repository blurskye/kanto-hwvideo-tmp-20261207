//! Metadata/update operations call the authenticated installation owner only.
use crate::connection::ClientError;
use kanto_contracts::update_metadata::*;
use std::future::Future;
pub trait UpdateMetadataConnection {
    fn installation_metadata(
        &self,
    ) -> impl Future<Output = Result<InstallationMetadata, ClientError>>;
    fn installation_licences(&self)
        -> impl Future<Output = Result<InstalledLicences, ClientError>>;
    fn check_update(
        &self,
        expected_revision: u64,
    ) -> impl Future<Output = Result<UpdateCheck, ClientError>>;
    fn preview_update(
        &self,
        expected_revision: u64,
        candidate_id: String,
    ) -> impl Future<Output = Result<UpdatePreview, ClientError>>;
    fn apply_update(
        &self,
        request: ApplyUpdate,
    ) -> impl Future<Output = Result<UpdateOutcome, ClientError>>;
    fn update_status(
        &self,
        operation_id: String,
    ) -> impl Future<Output = Result<UpdateOutcome, ClientError>>;
}
fn identifier(v: &str) -> bool {
    !v.is_empty() && v.len() <= 256 && !v.chars().any(char::is_control)
}
fn outcome(v: &UpdateOutcome, expected: &str) -> Result<(), ClientError> {
    let id = match v {
        UpdateOutcome::Accepted { operation_id }
        | UpdateOutcome::Blocked { operation_id, .. }
        | UpdateOutcome::Unknown { operation_id } => operation_id,
        UpdateOutcome::Applied {
            operation_id,
            installed,
        } => {
            if !installed.valid() {
                return Err(ClientError::InvalidResponse);
            }
            operation_id
        }
    };
    if id != expected {
        return Err(ClientError::InvalidResponse);
    }
    Ok(())
}
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: crate::service::Transport> UpdateMetadataConnection
    for crate::service::ServiceConnection<T>
{
    async fn installation_metadata(&self) -> Result<InstallationMetadata, ClientError> {
        let v: InstallationMetadata = self
            .json("/api/settings/updates/metadata", serde_json::json!({}))
            .await?;
        if !identifier(&v.runtime_id) || !v.daemon.valid() {
            return Err(ClientError::InvalidResponse);
        }
        Ok(v)
    }
    async fn installation_licences(&self) -> Result<InstalledLicences, ClientError> {
        let v: InstalledLicences = self
            .json("/api/settings/updates/licences", serde_json::json!({}))
            .await?;
        if !v.valid() {
            return Err(ClientError::InvalidResponse);
        }
        Ok(v)
    }
    async fn check_update(&self, expected_revision: u64) -> Result<UpdateCheck, ClientError> {
        let v: UpdateCheck = self
            .json(
                "/api/settings/updates/check",
                serde_json::json!({"expected_revision":expected_revision}),
            )
            .await?;
        match &v {
            UpdateCheck::Available {
                candidate,
                candidate_id,
                checked_at,
            } if !candidate.valid()
                || !valid_update_id(candidate_id)
                || !identifier(checked_at) =>
            {
                return Err(ClientError::InvalidResponse)
            }
            UpdateCheck::Current { checked_at } if !identifier(checked_at) => {
                return Err(ClientError::InvalidResponse)
            }
            _ => (),
        }
        Ok(v)
    }
    async fn preview_update(
        &self,
        expected_revision: u64,
        candidate_id: String,
    ) -> Result<UpdatePreview, ClientError> {
        if !valid_update_id(&candidate_id) {
            return Err(ClientError::InvalidRequest);
        }
        let v: UpdatePreview = self.json("/api/settings/updates/preview", serde_json::json!({"expected_revision":expected_revision,"candidate_id":candidate_id})).await?;
        if v.expected_revision != expected_revision
            || v.candidate_id != candidate_id
            || !valid_update_id(&v.preview_id)
            || v.impact.explanation.is_empty()
            || (v.can_apply && v.blocked_reason.is_some())
            || (!v.can_apply && v.blocked_reason.as_ref().is_none_or(|s| s.is_empty()))
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(v)
    }
    async fn apply_update(&self, request: ApplyUpdate) -> Result<UpdateOutcome, ClientError> {
        if !valid_update_id(&request.operation_id)
            || !valid_update_id(&request.preview_id)
            || !valid_update_id(&request.candidate_id)
        {
            return Err(ClientError::InvalidRequest);
        }
        let v = self
            .json(
                "/api/settings/updates/apply",
                serde_json::json!({"request":request}),
            )
            .await?;
        outcome(&v, &request.operation_id)?;
        Ok(v)
    }
    async fn update_status(&self, operation_id: String) -> Result<UpdateOutcome, ClientError> {
        if !valid_update_id(&operation_id) {
            return Err(ClientError::InvalidRequest);
        }
        let v = self
            .json(
                "/api/settings/updates/status",
                serde_json::json!({"operation_id":operation_id}),
            )
            .await?;
        outcome(&v, &operation_id)?;
        Ok(v)
    }
}
#[cfg(all(test, feature = "in-process-client"))]
mod tests {
    use super::*;
    use crate::in_process::{InProcessBody, InProcessConnection};
    #[tokio::test]
    async fn checks_only_fixed_metadata_route_with_revision_no_provider_request() {
        let c = InProcessConnection::from_dispatch(|path, body, streaming| {
            assert_eq!(path, "/api/settings/updates/check");
            assert_eq!(body, serde_json::json!({"expected_revision":7}));
            assert!(!streaming);
            let bytes = serde_json::to_vec(&UpdateCheck::Current {
                checked_at: "2026-10-06T00:00:00Z".into(),
            })
            .unwrap();
            Box::pin(async move { Ok(InProcessBody::from_bytes(bytes)) })
        });
        assert!(matches!(
            c.check_update(7).await.unwrap(),
            UpdateCheck::Current { .. }
        ));
    }
    #[tokio::test]
    async fn installed_licences_use_only_fixed_authenticated_route_and_keep_exact_notices() {
        let c = InProcessConnection::from_dispatch(|path, body, streaming| {
            assert_eq!(path, "/api/settings/updates/licences");
            assert_eq!(body, serde_json::json!({}));
            assert!(!streaming);
            let v = InstalledLicences {
                build_id: "installed-build".into(),
                complete: false,
                notices: vec![LicenceNotice {
                    package: "fixture".into(),
                    version: "1".into(),
                    expression: "MIT".into(),
                    notice: "Ω\r\n你好\n\n".into(),
                }],
            };
            let bytes = serde_json::to_vec(&v).unwrap();
            Box::pin(async move { Ok(InProcessBody::from_bytes(bytes)) })
        });
        let v = c.installation_licences().await.unwrap();
        assert!(!v.complete);
        assert_eq!(v.notices[0].notice, "Ω\r\n你好\n\n");
    }
    #[test]
    fn unknown_outcomes_remain_unknown_and_wrong_operation_is_rejected() {
        let v = UpdateOutcome::Unknown {
            operation_id: "one".into(),
        };
        assert!(outcome(&v, "one").is_ok());
        assert_eq!(outcome(&v, "two"), Err(ClientError::InvalidResponse));
    }
}
