use crate::connection::ClientError;
use kanto_contracts::tools::policy::*;
use std::future::Future;
pub trait PermissionsSettingsConnection {
    fn load_tool_policy(&self) -> impl Future<Output = Result<ToolPolicyView, ClientError>>;
    fn save_tool_policy(
        &self,
        request: SaveToolPolicy,
    ) -> impl Future<Output = Result<ToolPolicyView, ClientError>>;
}
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: crate::service::Transport> PermissionsSettingsConnection
    for crate::service::ServiceConnection<T>
{
    async fn load_tool_policy(&self) -> Result<ToolPolicyView, ClientError> {
        let view: ToolPolicyView = self
            .json("/api/settings/permissions/load", serde_json::json!({}))
            .await?;
        validate(&view)?;
        Ok(view)
    }
    async fn save_tool_policy(
        &self,
        request: SaveToolPolicy,
    ) -> Result<ToolPolicyView, ClientError> {
        let view: ToolPolicyView = self
            .json(
                "/api/settings/permissions/save",
                serde_json::json!({"request":request}),
            )
            .await?;
        validate(&view)?;
        if view.revision
            != request
                .expected_revision
                .checked_add(1)
                .ok_or(ClientError::InvalidRequest)?
            || view.policy != request.policy
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
}
fn validate(view: &ToolPolicyView) -> Result<(), ClientError> {
    if view.revision < 0 || view.policy.rules.len() > MAX_TOOL_RULES {
        Err(ClientError::InvalidResponse)
    } else {
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_revisions_are_not_permission_ack() {
        assert_eq!(
            validate(&ToolPolicyView {
                tools: vec![],
                revision: -1,
                policy: Default::default()
            }),
            Err(ClientError::InvalidResponse)
        );
    }
}
