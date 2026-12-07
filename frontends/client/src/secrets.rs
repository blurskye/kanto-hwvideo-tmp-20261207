//! Fixed protected-write routes over the existing authenticated selected transport.
use crate::connection::ClientError;
use kanto_contracts::secrets::*;
use std::future::Future;

/// An ID for a native draft, retained across retries and independent of process clocks.
#[cfg(feature = "iroh-client")]
pub fn new_secret_id() -> String {
    format!("secret-{:032x}", rand::random::<u128>())
}

/// Selected-machine transport for user-created secret namespaces.
pub trait SecretSpacesConnection {
    fn list_secret_spaces(&self) -> impl Future<Output = Result<Vec<SecretSpace>, ClientError>>;
    fn list_space_secrets(
        &self,
        id: String,
        after: Option<String>,
    ) -> impl Future<Output = Result<SecretList, ClientError>>;
    fn save_secret_space(
        &self,
        id: Option<String>,
        name: String,
    ) -> impl Future<Output = Result<SecretSpace, ClientError>>;
    fn delete_secret_space(&self, id: String) -> impl Future<Output = Result<(), ClientError>>;
    fn project_secret_spaces(
        &self,
        project: kanto_contracts::projects::SavedProjectIdentity,
    ) -> impl Future<Output = Result<ProjectSecretSpaces, ClientError>>;
    fn set_project_secret_spaces(
        &self,
        request: ProjectSecretSpaces,
    ) -> impl Future<Output = Result<ProjectSecretSpaces, ClientError>>;
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: crate::service::Transport> SecretSpacesConnection for crate::service::ServiceConnection<T> {
    async fn list_secret_spaces(&self) -> Result<Vec<SecretSpace>, ClientError> {
        let spaces: Vec<SecretSpace> = self
            .json("/api/settings/secrets/spaces/list", serde_json::json!({}))
            .await?;
        let mut ids = std::collections::BTreeSet::new();
        let mut names = std::collections::BTreeSet::new();
        if spaces.iter().any(|space| {
            !valid_space(space)
                || !ids.insert(&space.id)
                || !names.insert(space.name.to_lowercase())
        }) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(spaces)
    }

    async fn list_space_secrets(
        &self,
        id: String,
        after: Option<String>,
    ) -> Result<SecretList, ClientError> {
        let page = self
            .json(
                "/api/settings/secrets/spaces/secrets",
                serde_json::json!({"id":id,"after":after}),
            )
            .await?;
        validate_page(
            page,
            after.as_deref(),
            |owner| matches!(owner, SecretOwner::Space {id: saved} if saved == &id),
        )
    }

    async fn save_secret_space(
        &self,
        id: Option<String>,
        name: String,
    ) -> Result<SecretSpace, ClientError> {
        let saved: SecretSpace = self
            .json(
                "/api/settings/secrets/spaces/save",
                serde_json::json!({"id":id,"name":name}),
            )
            .await?;
        if !valid_space(&saved) || id.is_some_and(|id| id != saved.id) || saved.name != name.trim()
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(saved)
    }

    async fn delete_secret_space(&self, id: String) -> Result<(), ClientError> {
        self.json(
            "/api/settings/secrets/spaces/delete",
            serde_json::json!({"id":id}),
        )
        .await
    }

    async fn project_secret_spaces(
        &self,
        project: kanto_contracts::projects::SavedProjectIdentity,
    ) -> Result<ProjectSecretSpaces, ClientError> {
        let view: ProjectSecretSpaces = self
            .json(
                "/api/settings/secrets/projects/spaces",
                serde_json::json!({"project":project}),
            )
            .await?;
        if view.project != project
            || view.spaces.len() > 32
            || view.spaces.iter().any(|id| !valid_space_id(id))
            || view
                .spaces
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != view.spaces.len()
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }

    async fn set_project_secret_spaces(
        &self,
        mut request: ProjectSecretSpaces,
    ) -> Result<ProjectSecretSpaces, ClientError> {
        let view: ProjectSecretSpaces = self
            .json(
                "/api/settings/secrets/projects/spaces/save",
                serde_json::json!({"request":request}),
            )
            .await?;
        let mut seen = std::collections::BTreeSet::new();
        request.spaces.retain(|id| seen.insert(id.clone()));
        if view != request || view.spaces.iter().any(|id| !valid_space_id(id)) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
}

fn valid_space_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
fn valid_space(space: &SecretSpace) -> bool {
    valid_space_id(&space.id)
        && !space.name.is_empty()
        && space.name.len() <= 256
        && space.name.trim() == space.name
        && !space.name.eq_ignore_ascii_case("yours")
        && !space.name.chars().any(char::is_control)
}

pub trait SecretsConnection {
    /// Find SSH keys on the connected machine without fetching their contents.
    fn list_ssh_keys(&self) -> impl Future<Output = Result<Vec<SshKeyCandidate>, ClientError>>;
    /// Import selected keys directly into the connected machine's vault.
    fn import_ssh_keys(
        &self,
        keys: Vec<SshKeySelection>,
    ) -> impl Future<Output = Result<SshKeyImport, ClientError>>;
    fn list_secrets(
        &self,
        project_id: Option<String>,
        after: Option<String>,
    ) -> impl Future<Output = Result<SecretList, ClientError>>;
    fn list_bot_secrets(
        &self,
        bot_id: String,
        after: Option<String>,
    ) -> impl Future<Output = Result<SecretList, ClientError>> {
        async move {
            let _ = (bot_id, after);
            Err(ClientError::Incompatible)
        }
    }
    fn load_secret(
        &self,
        id: String,
    ) -> impl Future<Output = Result<Option<SecretView>, ClientError>>;
    fn save_secret(
        &self,
        request: SaveSecretRequest,
    ) -> impl Future<Output = Result<SecretView, ClientError>>;
    fn set_project_secret_grant(
        &self,
        request: SetProjectSecretGrant,
    ) -> impl Future<Output = Result<SetProjectSecretGrant, ClientError>>;
    fn revoke_secret(
        &self,
        request: ChangeSecretRequest,
    ) -> impl Future<Output = Result<SecretView, ClientError>>;
    fn delete_secret(
        &self,
        request: ChangeSecretRequest,
    ) -> impl Future<Output = Result<SecretView, ClientError>>;
    fn secret_audit(
        &self,
        id: String,
        before: Option<i64>,
    ) -> impl Future<Output = Result<SecretAuditPage, ClientError>>;
}
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: crate::service::Transport> SecretsConnection for crate::service::ServiceConnection<T> {
    async fn list_ssh_keys(&self) -> Result<Vec<SshKeyCandidate>, ClientError> {
        self.json("/api/settings/secrets/ssh/list", serde_json::json!({}))
            .await
    }
    async fn import_ssh_keys(
        &self,
        keys: Vec<SshKeySelection>,
    ) -> Result<SshKeyImport, ClientError> {
        self.json(
            "/api/settings/secrets/ssh/import",
            serde_json::json!({"keys":keys}),
        )
        .await
    }
    async fn list_secrets(
        &self,
        project_id: Option<String>,
        after: Option<String>,
    ) -> Result<SecretList, ClientError> {
        let page: SecretList = self
            .json(
                "/api/settings/secrets/list",
                serde_json::json!({"project_id":project_id,"after":after}),
            )
            .await?;
        validate_page(page, after.as_deref(), |owner| match owner {
            SecretOwner::You => true,
            SecretOwner::Project { id } => Some(id.as_str()) == project_id.as_deref(),
            _ => false,
        })
    }
    async fn list_bot_secrets(
        &self,
        bot_id: String,
        after: Option<String>,
    ) -> Result<SecretList, ClientError> {
        let page = self
            .json(
                "/api/settings/secrets/bot/list",
                serde_json::json!({"bot_id":bot_id,"after":after}),
            )
            .await?;
        validate_page(page, after.as_deref(), |owner| {
            owner.bot_id() == Some(&bot_id)
        })
    }
    async fn load_secret(&self, id: String) -> Result<Option<SecretView>, ClientError> {
        let view: Option<SecretView> = self
            .json("/api/settings/secrets/load", serde_json::json!({"id":id}))
            .await?;
        if let Some(view) = &view {
            validate_view(view)?;
            if view.reference.id != id {
                return Err(ClientError::InvalidResponse);
            }
        }
        Ok(view)
    }
    async fn save_secret(&self, request: SaveSecretRequest) -> Result<SecretView, ClientError> {
        let expected = request
            .expected_revision
            .unwrap_or(0)
            .checked_add(1)
            .ok_or(ClientError::InvalidRequest)?;
        let id = request.id.clone();
        let mut definition = request.definition.clone();
        let body = serde_json::json!({"request":request});
        drop(request); // input stays in protected request memory, never a view/cache
        let view: SecretView = self.json("/api/settings/secrets/save", body).await?;
        validate_view(&view)?;
        if expected > 1 && definition.metadata.is_none() {
            definition.metadata = view.definition.metadata.clone();
        }
        if view.reference.id != id
            || view.reference.revision != expected
            || view.definition != definition
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
    async fn set_project_secret_grant(
        &self,
        request: SetProjectSecretGrant,
    ) -> Result<SetProjectSecretGrant, ClientError> {
        let reply: SetProjectSecretGrant = self
            .json(
                "/api/settings/secrets/projects/grant",
                serde_json::json!({"request":request}),
            )
            .await?;
        if reply != request {
            return Err(ClientError::InvalidResponse);
        }
        Ok(reply)
    }
    async fn revoke_secret(&self, request: ChangeSecretRequest) -> Result<SecretView, ClientError> {
        retire(self, "/api/settings/secrets/revoke", request).await
    }
    async fn delete_secret(&self, request: ChangeSecretRequest) -> Result<SecretView, ClientError> {
        retire(self, "/api/settings/secrets/delete", request).await
    }
    async fn secret_audit(
        &self,
        id: String,
        before: Option<i64>,
    ) -> Result<SecretAuditPage, ClientError> {
        let page: SecretAuditPage = self
            .json(
                "/api/settings/secrets/audit",
                serde_json::json!({"id":id,"before":before}),
            )
            .await?;
        if page.entries.len() > 100 {
            return Err(ClientError::InvalidResponse);
        }
        let mut last = before.unwrap_or(i64::MAX);
        for row in &page.entries {
            if row.reference.id != id
                || row.reference.revision <= 0
                || row.sequence <= 0
                || row.sequence >= last
                || row.at < 0
            {
                return Err(ClientError::InvalidResponse);
            }
            last = row.sequence;
        }
        if page
            .next_before
            .is_some_and(|n| n != last || page.entries.len() != 100)
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(page)
    }
}
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
async fn retire<T: crate::service::Transport>(
    connection: &crate::service::ServiceConnection<T>,
    path: &'static str,
    request: ChangeSecretRequest,
) -> Result<SecretView, ClientError> {
    let revision = request.reference.revision.saturating_add(1);
    let view: SecretView = connection
        .json(path, serde_json::json!({"request":request}))
        .await?;
    validate_view(&view)?;
    if view.reference.id != request.reference.id
        || view.reference.revision != revision
        || view.state != SecretState::Revoked
    {
        return Err(ClientError::InvalidResponse);
    }
    Ok(view)
}
fn validate_page(
    page: SecretList,
    after: Option<&str>,
    matches_owner: impl Fn(&SecretOwner) -> bool,
) -> Result<SecretList, ClientError> {
    let mut last = after.unwrap_or("");
    if page.items.len() > 100 {
        return Err(ClientError::InvalidResponse);
    }
    for row in &page.items {
        validate_view(row)?;
        if !matches_owner(&row.definition.owner) || row.reference.id.as_str() <= last {
            return Err(ClientError::InvalidResponse);
        }
        last = &row.reference.id;
    }
    if page
        .next_after
        .as_deref()
        .is_some_and(|v| v != last || page.items.len() != 100)
    {
        return Err(ClientError::InvalidResponse);
    }
    Ok(page)
}
fn validate_view(view: &SecretView) -> Result<(), ClientError> {
    if view.reference.id.is_empty()
        || view.reference.revision <= 0
        || view.updated_at < 0
        || view.definition.consumers.len() > 32
        || matches!(&view.definition.owner, SecretOwner::Space {id} if !valid_space_id(id))
        || view
            .definition
            .metadata
            .as_ref()
            .is_some_and(|kind| !kind.is_valid())
    {
        Err(ClientError::InvalidResponse)
    } else {
        Ok(())
    }
}

#[cfg(all(test, feature = "in-process-client"))]
mod tests {
    use super::*;
    use crate::in_process::{InProcessBody, InProcessConnection};
    fn view() -> SecretView {
        SecretView {
            reference: SecretRef {
                id: "secret".into(),
                revision: 1,
            },
            definition: SecretDefinition {
                owner: kanto_contracts::secrets::SecretOwner::You,
                metadata: None,
                name: "Label".into(),
                expires_at: None,
                consumers: vec![SecretConsumer {
                    kind: SecretConsumerKind::ProxyPassword,
                    id: "proxy".into(),
                    slot: "password".into(),
                }],
            },
            state: SecretState::Configured,
            updated_at: 1,
        }
    }
    #[tokio::test]
    async fn protected_input_only_enters_write_route_and_ack_is_exact() {
        let c = InProcessConnection::from_dispatch(|path, body, streaming| {
            assert_eq!(path, "/api/settings/secrets/save");
            assert!(!streaming);
            assert_eq!(body["request"]["replacement"], "🔑\r\nvalue");
            assert!(body["request"].get("principal_id").is_none());
            let bytes = serde_json::to_vec(&view()).unwrap();
            Box::pin(async move { Ok(InProcessBody::from_bytes(bytes)) })
        });
        let request = SaveSecretRequest {
            id: "secret".into(),
            expected_revision: None,
            definition: view().definition,
            replacement: Some(SecretInput::new("🔑\r\nvalue".into())),
        };
        let response = c.save_secret(request).await.unwrap();
        assert!(!format!("{response:?}").contains("value"));
    }
    #[tokio::test]
    async fn legacy_update_accepts_preserved_metadata_in_the_ack() {
        let c = InProcessConnection::from_dispatch(|_, body, _| {
            assert!(body["request"]["definition"].get("metadata").is_none());
            let mut saved = view();
            saved.reference.revision = 2;
            saved.definition.metadata = Some(SecretMetadata::Ssh);
            let bytes = serde_json::to_vec(&saved).unwrap();
            Box::pin(async move { Ok(InProcessBody::from_bytes(bytes)) })
        });
        let saved = c
            .save_secret(SaveSecretRequest {
                id: "secret".into(),
                expected_revision: Some(1),
                definition: view().definition,
                replacement: None,
            })
            .await
            .unwrap();
        assert_eq!(saved.definition.metadata, Some(SecretMetadata::Ssh));
    }

    #[tokio::test]
    async fn wrong_resource_and_revision_are_not_matching_ack() {
        let c = InProcessConnection::from_dispatch(|_, _, _| {
            let mut wrong = view();
            wrong.reference.id = "other".into();
            let bytes = serde_json::to_vec(&wrong).unwrap();
            Box::pin(async move { Ok(InProcessBody::from_bytes(bytes)) })
        });
        assert_eq!(
            c.save_secret(SaveSecretRequest {
                id: "secret".into(),
                expected_revision: None,
                definition: view().definition,
                replacement: None
            })
            .await,
            Err(ClientError::InvalidResponse)
        );
    }
}
