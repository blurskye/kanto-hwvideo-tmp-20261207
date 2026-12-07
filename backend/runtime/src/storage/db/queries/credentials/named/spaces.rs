//! User-created namespace rows and their project grants.
use super::{remove_unused_value, retire, Denied};
use crate::storage::db::Transaction;
use kanto_contracts::{
    events::{AppEvent, ChangeDomain},
    secrets::{SecretRef, SecretSpace},
};

pub(crate) async fn list(
    tx: &mut Transaction<'_>,
    owner: &str,
) -> anyhow::Result<Vec<SecretSpace>> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "select id,name from secret_spaces where principal_id=$1 order by name_key,id",
    )
    .bind(owner)
    .fetch_all(&mut **tx.transaction_mut())
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name)| SecretSpace { id, name })
        .collect())
}

pub(crate) async fn require(tx: &mut Transaction<'_>, owner: &str, id: &str) -> anyhow::Result<()> {
    let exists: bool = sqlx::query_scalar(
        "select exists(select 1 from secret_spaces where principal_id=$1 and id=$2)",
    )
    .bind(owner)
    .bind(id)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    if !exists {
        return Err(Denied::Authority.into());
    }
    Ok(())
}

pub(crate) async fn save(
    tx: &mut Transaction<'_>,
    owner: &str,
    id: Option<String>,
    name: String,
    name_key: &str,
) -> anyhow::Result<SecretSpace> {
    let (id, changed) = if let Some(id) = id {
        require(tx, owner, &id).await?;
        let changed = sqlx::query(
            "update secret_spaces set name=$3,name_key=$4 where principal_id=$1 and id=$2
             and not exists(select 1 from secret_spaces where principal_id=$1 and name_key=$4 and id<>$2)",
        )
        .bind(owner).bind(&id).bind(&name).bind(name_key)
        .execute(&mut **tx.transaction_mut())
        .await?.rows_affected();
        (id, changed)
    } else {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let changed = sqlx::query(
            "insert into secret_spaces(id,principal_id,name,name_key) values($1,$2,$3,$4)
             on conflict(principal_id,name_key) do nothing",
        )
        .bind(&id)
        .bind(owner)
        .bind(&name)
        .bind(name_key)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
        (id, changed)
    };
    if changed != 1 {
        return Err(Denied::Conflict.into());
    }
    publish(tx, owner, ChangeDomain::Secrets);
    Ok(SecretSpace { id, name })
}

pub(crate) async fn delete(
    tx: &mut Transaction<'_>,
    owner: &str,
    id: &str,
    now: i64,
) -> anyhow::Result<()> {
    require(tx, owner, id).await?;
    let rows: Vec<(String, i64, Option<String>)> = sqlx::query_as(
        "select id,revision,value_key from named_secrets where principal_id=$1 and not deleted
         and json_extract(definition,'$.owner.kind')='space' and json_extract(definition,'$.owner.id')=$2",
    )
    .bind(owner).bind(id).fetch_all(&mut **tx.transaction_mut()).await?;
    for (id, revision, key) in rows {
        retire(tx, owner, &SecretRef { id, revision }, true, now).await?;
        if let Some(key) = key {
            remove_unused_value(tx, &key).await?;
        }
    }
    sqlx::query("delete from secret_spaces where principal_id=$1 and id=$2")
        .bind(owner)
        .bind(id)
        .execute(&mut **tx.transaction_mut())
        .await?;
    publish(tx, owner, ChangeDomain::Secrets);
    publish(tx, owner, ChangeDomain::Sidebar);
    Ok(())
}

pub(crate) async fn project_grants(
    tx: &mut Transaction<'_>,
    owner: &str,
    directory: Option<&str>,
) -> anyhow::Result<Vec<String>> {
    let Some(directory) = directory else {
        return Ok(Vec::new());
    };
    Ok(sqlx::query_scalar(
        "select g.space_id from project_secret_spaces g
         join secret_spaces s on s.id=g.space_id and s.principal_id=$1
         left join project_owners o on o.project_id=g.project_id
         join projects p on p.id=g.project_id and not p.forgotten
         join project_directories d on d.project_id=p.id and d.principal_id=$1
         join workspaces w on w.id=d.directory_id and w.principal_id=$1 and not w.forgotten
         where d.directory_id=$2 and (o.principal_id is null or o.principal_id=$1) order by g.position",
    ).bind(owner).bind(directory).fetch_all(&mut **tx.transaction_mut()).await?)
}

pub(crate) async fn set_project_grants(
    tx: &mut Transaction<'_>,
    owner: &str,
    project: i64,
    spaces: &[String],
) -> anyhow::Result<()> {
    for id in spaces {
        require(tx, owner, id).await?;
    }
    sqlx::query(
        "delete from project_secret_spaces where project_id=$1
                 and space_id in (select id from secret_spaces where principal_id=$2)",
    )
    .bind(project)
    .bind(owner)
    .execute(&mut **tx.transaction_mut())
    .await?;
    for (position, id) in spaces.iter().enumerate() {
        sqlx::query(
            "insert into project_secret_spaces(project_id,space_id,position) values($1,$2,$3)",
        )
        .bind(project)
        .bind(id)
        .bind(i64::try_from(position)?)
        .execute(&mut **tx.transaction_mut())
        .await?;
    }
    publish(tx, owner, ChangeDomain::Secrets);
    Ok(())
}

fn publish(tx: &mut Transaction<'_>, owner: &str, domain: ChangeDomain) {
    tx.publish(owner, AppEvent::DataChanged { domain });
}
