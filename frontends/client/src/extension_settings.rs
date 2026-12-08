use crate::connection::ClientError;
use kanto_contracts::extension_settings::*;
use sha2::{Digest, Sha256};
use std::future::Future;
pub trait ExtensionSettingsConnection {
    fn list_extensions(
        &self,
        after: Option<String>,
    ) -> impl Future<Output = Result<ExtensionPage, ClientError>>;
    fn install_extension(
        &self,
        request: InstallExtension,
    ) -> impl Future<Output = Result<ExtensionView, ClientError>>;
    fn configure_extension(
        &self,
        request: ConfigureExtension,
    ) -> impl Future<Output = Result<ExtensionView, ClientError>>;
    fn extension_versions(
        &self,
        reference: ExtensionRef,
        before: Option<i64>,
    ) -> impl Future<Output = Result<ExtensionVersionPage, ClientError>>;
    fn rollback_extension(
        &self,
        request: RollbackExtension,
    ) -> impl Future<Output = Result<ExtensionView, ClientError>>;
    fn uninstall_extension(
        &self,
        reference: ExtensionRef,
    ) -> impl Future<Output = Result<(), ClientError>>;
    fn inspect_extension_instructions(
        &self,
        reference: ExtensionRef,
    ) -> impl Future<Output = Result<String, ClientError>>;
}
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: crate::service::Transport> ExtensionSettingsConnection
    for crate::service::ServiceConnection<T>
{
    async fn list_extensions(&self, after: Option<String>) -> Result<ExtensionPage, ClientError> {
        let page: ExtensionPage = self
            .json_with(
                "/api/settings/extensions/list",
                serde_json::json!({"after":after}),
                crate::service::Deadline::Unary(crate::service::UNARY_DEADLINE),
                MAX_EXTENSION_PAGE_BYTES,
            )
            .await?;
        let mut last = after.as_deref().unwrap_or("");
        if page.items.len() > 100 {
            return Err(ClientError::InvalidResponse);
        }
        for v in &page.items {
            validate(v)?;
            if v.reference.id.as_str() <= last {
                return Err(ClientError::InvalidResponse);
            }
            last = &v.reference.id;
        }
        if page
            .next_after
            .as_deref()
            .is_some_and(|n| n != last || page.items.is_empty())
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(page)
    }
    async fn install_extension(
        &self,
        request: InstallExtension,
    ) -> Result<ExtensionView, ClientError> {
        let id = request.bundle.id().to_owned();
        let revision = request
            .expected_revision
            .map(|r| r.checked_add(1).ok_or(ClientError::InvalidRequest))
            .transpose()?;
        let digest = Sha256::digest(
            serde_json::to_vec(&request.bundle).map_err(|_| ClientError::InvalidRequest)?,
        )
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
        let (name, version, kind) = match &request.bundle {
            ExtensionBundle::Wasm { manifest, .. } => (
                manifest.name.clone(),
                manifest.version.clone(),
                ExtensionKind::Wasm,
            ),
            ExtensionBundle::Instructions { name, version, .. } => {
                (name.clone(), version.clone(), ExtensionKind::Instructions)
            }
        };
        let view: ExtensionView = self
            .json(
                "/api/settings/extensions/install",
                serde_json::json!({"request":request}),
            )
            .await?;
        validate(&view)?;
        if view.reference.id != id
            || revision.is_some_and(|r| view.reference.revision != r)
            || view.name != name
            || view.version != version
            || view.kind != kind
            || view.digest != digest
            || (request.expected_revision.is_none()
                && (view.enabled || !view.allowed_tools.is_empty() || view.instructions_granted))
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
    async fn configure_extension(
        &self,
        request: ConfigureExtension,
    ) -> Result<ExtensionView, ClientError> {
        let view: ExtensionView = self
            .json(
                "/api/settings/extensions/configure",
                serde_json::json!({"request":request}),
            )
            .await?;
        ack(
            &view,
            &request.reference.id,
            request
                .reference
                .revision
                .checked_add(1)
                .ok_or(ClientError::InvalidRequest)?,
        )?;
        if view.enabled != request.enabled
            || !crate::mcp_settings::same_tools(&view.allowed_tools, &request.allowed_tools)
            || !crate::mcp_settings::policy_ack(view.policy_revision, request.policy_revision)
            || view.instructions_granted != request.instructions_granted
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
    async fn extension_versions(
        &self,
        reference: ExtensionRef,
        before: Option<i64>,
    ) -> Result<ExtensionVersionPage, ClientError> {
        let page: ExtensionVersionPage = self
            .json(
                "/api/settings/extensions/versions",
                serde_json::json!({"reference":reference,"before":before}),
            )
            .await?;
        if page.reference != reference || page.revisions.len() > 100 {
            return Err(ClientError::InvalidResponse);
        }
        let mut last = before.unwrap_or(i64::MAX);
        for revision in &page.revisions {
            if *revision <= 0 || *revision >= last {
                return Err(ClientError::InvalidResponse);
            }
            last = *revision;
        }
        if page
            .next_before
            .is_some_and(|n| n != last || page.revisions.len() != 100)
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(page)
    }
    async fn rollback_extension(
        &self,
        request: RollbackExtension,
    ) -> Result<ExtensionView, ClientError> {
        let view: ExtensionView = self
            .json(
                "/api/settings/extensions/rollback",
                serde_json::json!({"request":request}),
            )
            .await?;
        ack(
            &view,
            &request.reference.id,
            request
                .reference
                .revision
                .checked_add(1)
                .ok_or(ClientError::InvalidRequest)?,
        )?;
        Ok(view)
    }
    async fn uninstall_extension(&self, reference: ExtensionRef) -> Result<(), ClientError> {
        self.json(
            "/api/settings/extensions/uninstall",
            serde_json::json!({"reference":reference}),
        )
        .await
    }
    async fn inspect_extension_instructions(
        &self,
        reference: ExtensionRef,
    ) -> Result<String, ClientError> {
        let text: String = self
            .json(
                "/api/settings/extensions/instructions",
                serde_json::json!({"reference":reference}),
            )
            .await?;
        if text.len() > 1024 * 1024 {
            return Err(ClientError::InvalidResponse);
        }
        Ok(text)
    }
}
fn validate(v: &ExtensionView) -> Result<(), ClientError> {
    if v.reference.id.is_empty()
        || v.reference.revision <= 0
        || v.policy_revision < 0
        || v.available_tools.len() > 128
        || v.allowed_tools
            .iter()
            .any(|t| !v.available_tools.contains(t))
    {
        Err(ClientError::InvalidResponse)
    } else {
        Ok(())
    }
}
fn ack(v: &ExtensionView, id: &str, revision: i64) -> Result<(), ClientError> {
    validate(v)?;
    if v.reference.id != id || v.reference.revision != revision {
        Err(ClientError::InvalidResponse)
    } else {
        Ok(())
    }
}
#[cfg(all(test, feature = "in-process-client"))]
mod tests {
    use super::*;
    #[tokio::test]
    async fn wrong_resource_ack_does_not_accept_installation() {
        let c = crate::in_process::InProcessConnection::from_dispatch(|path, body, _| {
            assert_eq!(path, "/api/settings/extensions/install");
            assert!(body["request"].get("principal").is_none());
            let v = ExtensionView {
                reference: ExtensionRef {
                    id: "other".into(),
                    revision: 1,
                },
                name: "Rules".into(),
                version: "1".into(),
                kind: ExtensionKind::Instructions,
                enabled: false,
                policy_revision: 0,
                allowed_tools: vec![],
                instructions_granted: false,
                available_tools: vec![],
                digest: "hash".into(),
                versions: vec![1],
            };
            let bytes = serde_json::to_vec(&v).unwrap();
            Box::pin(async move { Ok(crate::in_process::InProcessBody::from_bytes(bytes)) })
        });
        assert_eq!(
            c.install_extension(InstallExtension {
                expected_revision: None,
                bundle: ExtensionBundle::Instructions {
                    id: "rules".into(),
                    name: "Rules".into(),
                    version: "1".into(),
                    text: "字\r\n".into()
                }
            })
            .await,
            Err(ClientError::InvalidResponse)
        );
    }
}
