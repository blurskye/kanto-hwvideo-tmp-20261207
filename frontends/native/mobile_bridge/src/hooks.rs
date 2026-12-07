//! Hook settings use the same authenticated client operations as web Settings.
use crate::machines::{self, describe};
use kanto_client::{connection::ClientError, hooks::HooksConnection};
use kanto_contracts::hooks::*;

fn encode(value: &impl serde::Serialize) -> Result<String, String> {
    serde_json::to_string(value).map_err(|e| e.to_string())
}

pub(crate) async fn list(machine_id: String) -> Result<String, String> {
    let connection = machines::connection(&machine_id)?;
    encode(&connection.hooks().await.map_err(describe)?)
}

pub(crate) async fn identity(machine_id: String) -> Result<String, String> {
    machines::connection(&machine_id)?
        .hook_identity()
        .await
        .map_err(describe)
}

macro_rules! mutation {
    ($name:ident, $request:ty, $method:ident) => {
        pub(crate) async fn $name(machine_id: String, request: String) -> Result<String, String> {
            let request: $request = serde_json::from_str(&request).map_err(|e| e.to_string())?;
            let connection = machines::connection(&machine_id)?;
            encode(&connection.$method(request).await.map_err(describe)?)
        }
    };
}
mutation!(save, HookSaveRequest, save_hook);
mutation!(enable, HookEnableRequest, enable_hook);
mutation!(delete, HookDeleteRequest, delete_hook);
mutation!(activity, HookActivityRequest, hook_activity);

fn refused(error: ClientError) -> String {
    if error.definitely_rejected() || error == ClientError::Conflict {
        "hook_refused".into()
    } else {
        describe(error)
    }
}

fn replay_error(error: ClientError) -> String {
    match error {
        ClientError::Conflict => "hook_refused".into(),
        other => describe(other),
    }
}

pub(crate) async fn duplicate(machine_id: String, request: String) -> Result<String, String> {
    let request: HookDuplicateRequest =
        serde_json::from_str(&request).map_err(|_| "hook_refused".to_owned())?;
    let connection = machines::connection(&machine_id)?;
    encode(
        &connection
            .duplicate_hook(request)
            .await
            .map_err(replay_error)?,
    )
}

pub(crate) fn preview_import(request: String) -> Result<String, String> {
    let drafts: Vec<HookDraft> =
        serde_json::from_str(&request).map_err(|_| "hook_refused".to_owned())?;
    if !(1..=32).contains(&drafts.len()) {
        return Err("hook_refused".into());
    }
    encode(&drafts)
}

pub(crate) async fn import(machine_id: String, request: String) -> Result<String, String> {
    let request: HookImportRequest =
        serde_json::from_str(&request).map_err(|_| "hook_refused".to_owned())?;
    let connection = machines::connection(&machine_id).map_err(|_| "hook_refused".to_owned())?;
    encode(&connection.import_hooks(request).await.map_err(refused)?)
}

fn test_error(error: ClientError) -> String {
    match error {
        ClientError::Unauthorized | ClientError::Forbidden | ClientError::Conflict => {
            "hook_refused".into()
        }
        other => describe(other),
    }
}

pub(crate) async fn test(machine_id: String, request: String) -> Result<String, String> {
    let request: HookTestRequest =
        serde_json::from_str(&request).map_err(|_| "hook_refused".to_owned())?;
    let connection = machines::connection(&machine_id).map_err(|_| "hook_refused".to_owned())?;
    encode(&connection.test_hook(request).await.map_err(test_error)?)
}

pub(crate) async fn preview(
    machine_id: String,
    id: String,
    revision: i64,
) -> Result<String, String> {
    let connection = machines::connection(&machine_id)?;
    encode(
        &connection
            .preview_hook_test(id, revision)
            .await
            .map_err(describe)?,
    )
}
