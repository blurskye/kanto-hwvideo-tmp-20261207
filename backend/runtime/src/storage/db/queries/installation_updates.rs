//! Installation journaling/CAS; queries never install or restart a process.
use crate::storage::db::Transaction;
use kanto_contracts::update_metadata::*;
pub(crate) async fn authorize(tx: &mut Transaction<'_>, principal: &str) -> anyhow::Result<()> {
    crate::storage::db::queries::credentials::named::authorize(tx, principal, None, true).await
}
/// Private verified capture, never accepted from a client DTO. Candidate IDs
/// cannot be reused to substitute a different artifact under an old preview.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Capture {
    pub runtime_id: String,
    pub installed: InstalledBuild,
    pub candidate: InstalledBuild,
}
pub(crate) async fn save_preview(
    tx: &mut Transaction<'_>,
    principal: &str,
    preview: &UpdatePreview,
    capture: &Capture,
) -> anyhow::Result<()> {
    sqlx::query("insert into installation_update_previews(preview_id,principal_id,revision,candidate_id,preview_json,capture_json) values($1,$2,$3,$4,$5,$6)")
        .bind(&preview.preview_id).bind(principal).bind(i64::try_from(preview.expected_revision)?).bind(&preview.candidate_id).bind(serde_json::to_string(preview)?).bind(serde_json::to_string(capture)?)
        .execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}
pub(crate) async fn preview(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<(UpdatePreview, Capture)>> {
    let row:Option<(String,String)>=sqlx::query_as("select preview_json,capture_json from installation_update_previews where principal_id=$1 and preview_id=$2")
        .bind(principal).bind(id).fetch_optional(&mut **tx.transaction_mut()).await?;
    row.map(|(j, c)| {
        anyhow::ensure!(
            j.len() <= 8192 && c.len() <= 4096,
            "Preview exceeds bounds."
        );
        Ok((serde_json::from_str(&j)?, serde_json::from_str(&c)?))
    })
    .transpose()
}
pub(crate) struct Operation {
    pub request: ApplyUpdate,
    pub capture: Capture,
    pub outcome: UpdateOutcome,
    pub dispatched: bool,
}
pub(crate) async fn operation(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<Operation>> {
    let row:Option<(String,String,String,bool)>=sqlx::query_as("select request_json,capture_json,outcome_json,dispatched from installation_update_operations where principal_id=$1 and operation_id=$2")
        .bind(principal).bind(id).fetch_optional(&mut **tx.transaction_mut()).await?;
    row.map(|(r, c, o, dispatched)| {
        anyhow::ensure!(
            r.len() <= 4096 && c.len() <= 4096 && o.len() <= 8192,
            "Update journal exceeds bounds."
        );
        Ok(Operation {
            request: serde_json::from_str(&r)?,
            capture: serde_json::from_str(&c)?,
            outcome: serde_json::from_str(&o)?,
            dispatched,
        })
    })
    .transpose()
}
pub(crate) async fn accept(
    tx: &mut Transaction<'_>,
    principal: &str,
    request: &ApplyUpdate,
    capture: &Capture,
    outcome: &UpdateOutcome,
) -> anyhow::Result<bool> {
    Ok(sqlx::query("insert into installation_update_operations(operation_id,principal_id,request_json,capture_json,outcome_json) values($1,$2,$3,$4,$5) on conflict(operation_id) do nothing")
        .bind(&request.operation_id).bind(principal).bind(serde_json::to_string(request)?).bind(serde_json::to_string(capture)?).bind(serde_json::to_string(outcome)?).execute(&mut **tx.transaction_mut()).await?.rows_affected()==1)
}
pub(crate) async fn dispatch(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
) -> anyhow::Result<bool> {
    // Unknown is persisted before external activation; status/recovery never replays.
    Ok(sqlx::query("update installation_update_operations set dispatched=1,outcome_json=$1 where principal_id=$2 and operation_id=$3 and dispatched=0")
        .bind(serde_json::to_string(&UpdateOutcome::Unknown {operation_id:id.into()})?).bind(principal).bind(id)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected()==1)
}
pub(crate) async fn settle(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
    outcome: &UpdateOutcome,
) -> anyhow::Result<()> {
    sqlx::query("update installation_update_operations set outcome_json=$1 where principal_id=$2 and operation_id=$3")
        .bind(serde_json::to_string(outcome)?).bind(principal).bind(id).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}
#[cfg(test)]
pub(crate) async fn fixture(url: &str) -> crate::storage::db::Database {
    let db = crate::storage::db::Database::connect(url).await.unwrap();
    crate::storage::db::queries::identity::migrate(&db)
        .await
        .unwrap();
    sqlx::raw_sql(include_str!("../migrations/installation_updates.sql"))
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('alice','Alice','admin',true,1,1),('bob','Bob','admin',true,1,1)").execute(db.pool()).await.unwrap();
    db
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn commit_precedes_dispatch_scopes_identity_and_never_reclaims_unknown() {
        let db = fixture("sqlite::memory:").await;
        let request = ApplyUpdate {
            operation_id: "once".into(),
            expected_revision: 7,
            preview_id: "preview".into(),
            candidate_id: "candidate".into(),
        };
        let installed = InstalledBuild {
            version: "1".into(),
            build_id: "installed".into(),
            source_revision: "source".into(),
            target: "target".into(),
            installed_at: None,
        };
        let capture = Capture {
            runtime_id: "runtime".into(),
            candidate: installed.clone(),
            installed,
        };
        let mut tx = db.write_transaction().await.unwrap();
        authorize(&mut tx, "alice").await.unwrap();
        let accepted = UpdateOutcome::Accepted {
            operation_id: "once".into(),
        };
        assert!(accept(&mut tx, "alice", &request, &capture, &accepted)
            .await
            .unwrap());
        tx.rollback().await.unwrap();
        let mut tx = db.write_transaction().await.unwrap();
        assert!(operation(&mut tx, "alice", "once").await.unwrap().is_none());
        assert!(accept(&mut tx, "alice", &request, &capture, &accepted)
            .await
            .unwrap());
        tx.commit().await.unwrap();
        let mut tx = db.write_transaction().await.unwrap();
        assert!(operation(&mut tx, "bob", "once").await.unwrap().is_none());
        assert!(!accept(&mut tx, "bob", &request, &capture, &accepted)
            .await
            .unwrap());
        assert!(dispatch(&mut tx, "alice", "once").await.unwrap());
        tx.commit().await.unwrap();
        let mut tx = db.write_transaction().await.unwrap();
        assert!(!dispatch(&mut tx, "alice", "once").await.unwrap());
        assert!(matches!(
            operation(&mut tx, "alice", "once")
                .await
                .unwrap()
                .unwrap()
                .outcome,
            UpdateOutcome::Unknown { .. }
        ));
        tx.rollback().await.unwrap();
        sqlx::query("update users set role='user' where id='alice'")
            .execute(db.pool())
            .await
            .unwrap();
        let mut tx = db.transaction().await.unwrap();
        assert!(authorize(&mut tx, "alice").await.is_err());
    }
}
