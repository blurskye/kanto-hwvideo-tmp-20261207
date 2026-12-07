//! Portable export and previewed import on the selected authenticated machine.
use crate::api::BackupImportOutcome;
use crate::machines::{self, describe};
use kanto_client::bots::BotConnection;
use kanto_client::data_maintenance::import_apply_refused;
use kanto_contracts::data_maintenance::{
    ApplyImportRequest, ExportRequest, ImportPreviewRequest, MAX_BACKUP_BYTES,
};

pub(crate) async fn bots(machine_id: String) -> Result<String, String> {
    let connection = machines::connection(&machine_id)?;
    let bots = connection.bots().await.map_err(describe)?;
    let choices: Vec<_> = bots
        .into_iter()
        .map(|bot| serde_json::json!({"id": bot.id, "name": bot.name}))
        .collect();
    serde_json::to_string(&choices).map_err(describe)
}

pub(crate) async fn export(machine_id: String, request: String) -> Result<String, String> {
    let request: ExportRequest = serde_json::from_str(&request).map_err(describe)?;
    let connection = machines::connection(&machine_id)?;
    let backup = connection.export_backup(request).await.map_err(describe)?;
    serde_json::to_string(&backup).map_err(describe)
}

pub(crate) async fn preview(machine_id: String, request: String) -> Result<String, String> {
    // The envelope includes the destination ID in addition to the backup itself.
    if request.len() > MAX_BACKUP_BYTES + 4096 {
        return Err("Choose a file smaller than 8 MiB.".into());
    }
    let request: ImportPreviewRequest = serde_json::from_str(&request).map_err(describe)?;
    let connection = machines::connection(&machine_id)?;
    let preview = connection.preview_import(request).await.map_err(describe)?;
    serde_json::to_string(&preview).map_err(describe)
}

pub(crate) async fn apply(
    machine_id: String,
    request: String,
) -> Result<BackupImportOutcome, String> {
    use BackupImportOutcome::{Applied, Refused};

    let Ok(request) = serde_json::from_str::<ApplyImportRequest>(&request) else {
        return Ok(Refused);
    };
    let Ok(connection) = machines::connection(&machine_id) else {
        return Ok(Refused);
    };
    let observe_only = request.observe_only;
    match connection.apply_import(request).await {
        Ok(_) => Ok(Applied),
        Err(error) if !observe_only && import_apply_refused(&error) => Ok(Refused),
        Err(error) => Err(describe(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::data_maintenance::ImportChoice;
    #[test]
    fn phone_import_json_keeps_bound_choices_and_rejects_unknown_ones() {
        let json = r#"{"preview_id":"p","expected_revision":1,"decisions":[
          {"key":{"preview_id":"p","revision":1,"position":1,"kind":"agent_profile"},"choice":"keep_both"},
          {"key":{"preview_id":"p","revision":1,"position":0,"kind":"agent_profile"},"choice":"skip"}]}"#;
        let request: ApplyImportRequest = serde_json::from_str(json).unwrap();
        let result: ApplyImportRequest =
            serde_json::from_str(&serde_json::to_string(&request).unwrap()).unwrap();
        assert_eq!(result, request);
        assert_eq!(result.normalized_decisions().unwrap()[0].key.position, 0);
        assert!(
            serde_json::from_str::<ApplyImportRequest>(&json.replace("skip", "overwrite")).is_err()
        );
        let replace: ApplyImportRequest =
            serde_json::from_str(&json.replace("skip", "replace")).unwrap();
        assert!(replace
            .decisions
            .iter()
            .any(|decision| decision.choice == ImportChoice::Replace));
    }
}
