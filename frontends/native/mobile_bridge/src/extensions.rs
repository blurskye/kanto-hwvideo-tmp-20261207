//! Revisioned settings for extensions installed on a paired machine.

use crate::api::{
    PhoneExtensionPage, PhoneExtensionRef, PhoneExtensionVersionPage, PhoneExtensionView,
};
use crate::machines::{self, describe};
use kanto_client::extension_settings::ExtensionSettingsConnection;
use kanto_contracts::extension_settings::{
    ConfigureExtension, ExtensionRef, ExtensionView, RollbackExtension,
};
use kanto_frontend_shared::presentation::extensions::extension_kind_label;

pub(crate) async fn install(machine_id: String, request: String) -> Result<(), String> {
    let request = serde_json::from_str(&request).map_err(|e| e.to_string())?;
    machines::connection(&machine_id)?
        .install_extension(request)
        .await
        .map(|_| ())
        .map_err(describe)
}

pub(crate) async fn list(
    machine_id: String,
    after: Option<String>,
) -> Result<PhoneExtensionPage, String> {
    let connection = machines::connection(&machine_id)?;
    let page = connection.list_extensions(after).await.map_err(describe)?;
    Ok(PhoneExtensionPage {
        items: page.items.into_iter().map(Into::into).collect(),
        next_after: page.next_after,
    })
}

pub(crate) async fn configure(
    machine_id: String,
    reference: PhoneExtensionRef,
    enabled: bool,
    granted_tools: Vec<String>,
    instructions_granted: bool,
) -> Result<PhoneExtensionView, String> {
    let connection = machines::connection(&machine_id)?;
    write_configuration(
        &connection,
        reference,
        enabled,
        granted_tools,
        instructions_granted,
    )
    .await
}

async fn write_configuration(
    connection: &impl ExtensionSettingsConnection,
    reference: PhoneExtensionRef,
    enabled: bool,
    granted_tools: Vec<String>,
    instructions_granted: bool,
) -> Result<PhoneExtensionView, String> {
    let reference = ExtensionRef::from(reference);
    let mut after = None;
    let policy_revision = loop {
        let page = connection.list_extensions(after).await.map_err(describe)?;
        if let Some(current) = page
            .items
            .into_iter()
            .find(|item| item.reference == reference)
        {
            break current.policy_revision;
        }
        after = page.next_after;
        if after.is_none() {
            return Err(describe(kanto_client::connection::ClientError::Conflict));
        }
    };
    connection
        .configure_extension(ConfigureExtension {
            reference,
            enabled,
            policy_revision,
            allowed_tools: granted_tools,
            instructions_granted,
        })
        .await
        .map(Into::into)
        .map_err(describe)
}

pub(crate) async fn versions(
    machine_id: String,
    reference: PhoneExtensionRef,
    before: Option<i64>,
) -> Result<PhoneExtensionVersionPage, String> {
    let connection = machines::connection(&machine_id)?;
    let page = connection
        .extension_versions(reference.into(), before)
        .await
        .map_err(describe)?;
    Ok(PhoneExtensionVersionPage {
        reference: page.reference.into(),
        revisions: page.revisions,
        next_before: page.next_before,
    })
}

pub(crate) async fn rollback(
    machine_id: String,
    reference: PhoneExtensionRef,
    version_revision: i64,
) -> Result<PhoneExtensionView, String> {
    let connection = machines::connection(&machine_id)?;
    restore_version(&connection, reference, version_revision).await
}

async fn restore_version(
    connection: &impl ExtensionSettingsConnection,
    reference: PhoneExtensionRef,
    version_revision: i64,
) -> Result<PhoneExtensionView, String> {
    connection
        .rollback_extension(RollbackExtension {
            reference: reference.into(),
            version_revision,
        })
        .await
        .map(Into::into)
        .map_err(describe)
}

pub(crate) async fn uninstall(
    machine_id: String,
    reference: PhoneExtensionRef,
) -> Result<(), String> {
    let connection = machines::connection(&machine_id)?;
    remove_extension(&connection, reference).await
}

async fn remove_extension(
    connection: &impl ExtensionSettingsConnection,
    reference: PhoneExtensionRef,
) -> Result<(), String> {
    connection
        .uninstall_extension(reference.into())
        .await
        .map_err(describe)
}

impl From<PhoneExtensionRef> for ExtensionRef {
    fn from(value: PhoneExtensionRef) -> Self {
        Self {
            id: value.id,
            revision: value.revision,
        }
    }
}

impl From<ExtensionRef> for PhoneExtensionRef {
    fn from(value: ExtensionRef) -> Self {
        Self {
            id: value.id,
            revision: value.revision,
        }
    }
}

impl From<ExtensionView> for PhoneExtensionView {
    fn from(value: ExtensionView) -> Self {
        Self {
            reference: value.reference.into(),
            name: value.name,
            version: value.version,
            kind: extension_kind_label(value.kind).to_owned(),
            enabled: value.enabled,
            available_tools: value.available_tools,
            granted_tools: value.allowed_tools,
            instructions_granted: value.instructions_granted,
            digest: value.digest,
            versions: value.versions,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_client::{
        connection::ClientError,
        in_process::{InProcessBody, InProcessConnection},
    };
    use serde_json::json;

    #[tokio::test]
    async fn extension_configuration_sends_only_the_selected_grants_and_intent() {
        let connection = InProcessConnection::from_dispatch(|path, body, _| {
            let response = match path {
                "/api/settings/extensions/list" => json!({
                    "items":[{
                        "reference":{"id":"plugin","revision":7},"name":"Plugin","version":"2",
                        "kind":"wasm","enabled":false,"policy_revision":5,"allowed_tools":[],
                        "instructions_granted":false,"available_tools":["read","write"],"digest":"hash","versions":[7]
                    }],"next_after":null
                }),
                "/api/settings/extensions/configure" => {
                    assert_eq!(
                        body["request"],
                        json!({
                            "reference":{"id":"plugin","revision":7},
                            "enabled":false,"policy_revision":5,"allowed_tools":["read"],"instructions_granted":false
                        })
                    );
                    json!({
                        "reference":{"id":"plugin","revision":8},"name":"Plugin","version":"2",
                        "kind":"wasm","enabled":false,"policy_revision":6,"allowed_tools":["read"],"instructions_granted":false,
                        "available_tools":["read","write"],"digest":"hash","versions":[7,8]
                    })
                }
                _ => panic!("unexpected request: {path}"),
            };
            Box::pin(async move {
                Ok(InProcessBody::from_bytes(
                    serde_json::to_vec(&response).unwrap(),
                ))
            })
        });
        let reference = PhoneExtensionRef {
            id: "plugin".into(),
            revision: 7,
        };
        let view = write_configuration(&connection, reference, false, vec!["read".into()], false)
            .await
            .unwrap();
        assert_eq!(view.reference.revision, 8);
        assert!(!view.enabled);
        assert_eq!(view.granted_tools, ["read"]);
        assert_eq!(view.available_tools, ["read", "write"]);
    }

    #[tokio::test]
    async fn extension_version_actions_keep_the_exact_reference_and_reject_stale_replies() {
        let connection = InProcessConnection::from_dispatch(|path, body, _| {
            let reference = json!({"id":"plugin","revision":7});
            match path {
                "/api/settings/extensions/rollback" => {
                    assert_eq!(
                        body["request"],
                        json!({"reference":reference,"version_revision":3})
                    );
                    let stale = json!({
                        "reference":{"id":"plugin","revision":7},"name":"Plugin","version":"1",
                        "kind":"wasm","enabled":false,"policy_revision":0,"allowed_tools":[],"instructions_granted":false,
                        "available_tools":[],"digest":"hash","versions":[3,7]
                    });
                    Box::pin(async move {
                        Ok(InProcessBody::from_bytes(
                            serde_json::to_vec(&stale).unwrap(),
                        ))
                    })
                }
                "/api/settings/extensions/uninstall" => {
                    assert_eq!(body["reference"], reference);
                    Box::pin(async { Err(ClientError::InvalidRequest) })
                }
                _ => panic!("unexpected request: {path}"),
            }
        });
        let reference = PhoneExtensionRef {
            id: "plugin".into(),
            revision: 7,
        };
        assert!(restore_version(&connection, reference.clone(), 3)
            .await
            .is_err());
        assert!(remove_extension(&connection, reference).await.is_err());
    }
}
