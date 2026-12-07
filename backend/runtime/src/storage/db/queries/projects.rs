//! Project storage: project records, ownership, directory links, workspace
//! roots and the transaction-scoped steps of a project selection. Directory
//! registration, lease and principal authority stay with `crate::projects`.
use crate::storage::db::{with_transaction, Database, Transaction};
use anyhow::Context;
use kanto_contracts::conversations::sessions::StoredProject;
use kanto_contracts::events::{AppEvent, ChangeDomain};
use kanto_contracts::projects::{ProjectDirectory, ProjectSelection, SavedProjectIdentity};

#[cfg(test)]
mod tests;

/// Disposable native-effect revocation/restore probe; real epoch triggers run.
#[cfg(any(test, feature = "test-support"))]
pub async fn fixture_set_workspace_owner(
    database: &Database,
    directory: &str,
    owner: &str,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    let changed = sqlx::query("update workspaces set principal_id=$2 where id=$1")
        .bind(directory)
        .bind(owner)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
    anyhow::ensure!(changed == 1, "Disposable workspace was not found.");
    tx.commit().await
}

/// `workspaces` and `workspace_selections` are created before the project
/// ownership and directory links that reference them.
pub async fn migrate_workspaces(database: &Database) -> anyhow::Result<()> {
    for query in [
        "create table if not exists workspaces(id text primary key, principal_id text not null, label text not null, path text not null, device text not null, inode text not null)",
        "create table if not exists workspace_selections(principal_id text primary key, workspace_id text not null references workspaces(id))",
        "create table if not exists scratch_folders(workspace_id text primary key, chat_id bigint unique)",
    ] {
        {
            let pool = database.pool();
                sqlx::query(query).execute(pool).await?;
        }
    }
    Ok(())
}

/// Record one principal-visible workspace root. Same identifiers keep the
/// existing label and identity stable.
pub(crate) async fn upsert_workspace_in(
    tx: &mut Transaction<'_>,
    id: &str,
    principal_id: &str,
    label: &str,
    path: &str,
    device: &str,
    inode: &str,
) -> anyhow::Result<()> {
    let conn = tx.transaction_mut();
    sqlx::query("insert into workspaces(id,principal_id,label,path,device,inode) values($1,$2,$3,$4,$5,$6) on conflict(id) do nothing")
        .bind(id).bind(principal_id).bind(label).bind(path).bind(device).bind(inode)
        .execute(&mut **conn).await?;
    let exact: bool = sqlx::query_scalar("select exists(select 1 from workspaces where id=$1 and principal_id=$2 and path=$3 and device=$4 and inode=$5)")
        .bind(id).bind(principal_id).bind(path).bind(device).bind(inode)
        .fetch_one(&mut **conn).await?;
    anyhow::ensure!(
        exact,
        "The registered directory changed. Reopen the saved project."
    );
    let restored = sqlx::query("update workspaces set forgotten=0 where id=$1 and principal_id=$2 and forgotten=1
        and exists(select 1 from users where id=$2 and enabled=true and role='admin')
        and exists(select 1 from project_directories d join project_owners o on o.project_id=d.project_id and o.principal_id=d.principal_id
                   where d.directory_id=$1 and d.principal_id=$2)")
        .bind(id).bind(principal_id).execute(&mut **conn).await?.rows_affected() == 1;
    if restored {
        sqlx::query("update projects set forgotten=0 where id=(select project_id from project_directories where principal_id=$1 and directory_id=$2)")
            .bind(principal_id).bind(id).execute(&mut **conn).await?;
        tx.publish(
            principal_id,
            AppEvent::DataChanged {
                domain: ChangeDomain::Sidebar,
            },
        );
    }
    Ok(())
}

const PROJECT_WORKSPACE: &str = "from workspaces w
    left join project_directories d on d.directory_id=w.id and d.principal_id=w.principal_id
    left join project_owners o on o.project_id=d.project_id
    where w.principal_id=$1 and (o.principal_id is null or o.principal_id=$1)
      and not exists(select 1 from scratch_folders s where s.workspace_id=w.id)";

/// Prefer an already registered identity (its ID may predate relocation).
pub(crate) async fn registered_at(
    tx: &mut Transaction<'_>,
    principal: &str,
    path: &str,
    device: &str,
    inode: &str,
) -> anyhow::Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "select id from workspaces where principal_id=$1 and path=$2 and device=$3 and inode=$4
        and not exists(select 1 from scratch_folders where workspace_id=workspaces.id)
        order by forgotten,id limit 1",
    )
    .bind(principal)
    .bind(path)
    .bind(device)
    .bind(inode)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?)
}

/// Visible registered roots and their project links.
pub(crate) async fn list_workspaces(
    database: &Database,
    principal: &str,
) -> anyhow::Result<Vec<ProjectDirectory>> {
    let mut sql = sqlx::QueryBuilder::new(format!(
        "select w.id,w.label,w.path,d.project_id {PROJECT_WORKSPACE} and w.forgotten=0 order by w.label,w.id"
    ));
    let rows: Vec<(String, String, String, Option<i64>)> = sql
        .build_query_as()
        .bind(principal)
        .fetch_all(database.pool())
        .await?;
    Ok(rows
        .into_iter()
        .map(|(id, label, path, record_id)| ProjectDirectory {
            id,
            label,
            path,
            record_id,
        })
        .collect())
}

/// The exact project workspace, including forgotten roots retained by existing chats.
pub(crate) async fn project_directory(
    database: &Database,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<ProjectDirectory>> {
    let row: Option<(String, String, String, Option<i64>, Option<String>)> = sqlx::query_as(
        "select w.id,w.label,w.path,d.project_id,o.principal_id
         from workspaces w
         left join project_directories d on d.directory_id=w.id and d.principal_id=w.principal_id
         left join project_owners o on o.project_id=d.project_id
         where w.principal_id=$1 and w.id=$2
           and not exists(select 1 from scratch_folders s where s.workspace_id=w.id)",
    )
    .bind(principal)
    .bind(id)
    .fetch_optional(database.pool())
    .await?;
    let Some((id, label, path, record_id, owner)) = row else {
        return Ok(None);
    };
    anyhow::ensure!(
        owner.as_deref().is_none_or(|owner| owner == principal),
        "You no longer have access to this project."
    );
    Ok(Some(ProjectDirectory {
        id,
        label,
        path,
        record_id,
    }))
}

pub(crate) async fn visible_workspace_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    directory: Option<&str>,
    project: Option<i64>,
) -> anyhow::Result<Option<(ProjectDirectory, String, String)>> {
    let filter = if directory.is_some() {
        "w.id=$2"
    } else {
        "d.project_id=$2"
    };
    let mut sql = sqlx::QueryBuilder::new(format!(
        "select w.id,w.label,w.path,d.project_id,w.device,w.inode {PROJECT_WORKSPACE}
         and w.forgotten=0 and {filter}"
    ));
    let query = sql.build_query_as().bind(principal);
    let query = if let Some(directory) = directory {
        query.bind(directory)
    } else {
        query.bind(project)
    };
    let row: Option<(String, String, String, Option<i64>, String, String)> =
        query.fetch_optional(&mut **tx.transaction_mut()).await?;
    Ok(row.map(|(id, label, path, record_id, device, inode)| {
        (
            ProjectDirectory {
                id,
                label,
                path,
                record_id,
            },
            device,
            inode,
        )
    }))
}

pub(crate) async fn visible_project_location_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    project: i64,
) -> anyhow::Result<Option<Option<String>>> {
    Ok(sqlx::query_scalar(
        "select p.location from projects p
        left join project_owners o on o.project_id=p.id
        where p.id=$1 and p.forgotten=0 and (o.principal_id is null or o.principal_id=$2)",
    )
    .bind(project)
    .bind(principal)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?)
}

/// An explicit chat selection. A private scratch folder only belongs to its own chat.
pub(crate) async fn admission_directory(
    database: &Database,
    principal: &str,
    id: &str,
    chat: i64,
) -> anyhow::Result<Option<(ProjectDirectory, bool)>> {
    let row: Option<(String, String, Option<i64>, bool)> = sqlx::query_as(
        "select w.label,w.path,d.project_id,s.workspace_id is not null
         from workspaces w
         left join project_directories d on d.directory_id=w.id and d.principal_id=w.principal_id
         left join scratch_folders s on s.workspace_id=w.id
         where w.principal_id=$1 and w.id=$2 and w.forgotten=0
         and (s.workspace_id is null or s.chat_id=$3)",
    )
    .bind(principal)
    .bind(id)
    .bind(chat)
    .fetch_optional(database.pool())
    .await?;
    Ok(row.map(|(label, path, record_id, scratch)| {
        (
            ProjectDirectory {
                id: id.to_owned(),
                label,
                path,
                record_id,
            },
            scratch,
        )
    }))
}

/// The workspace the principal last selected, if any.
pub async fn selected_workspace(
    database: &Database,
    principal_id: &str,
) -> anyhow::Result<Option<String>> {
    let query = "select s.workspace_id from workspace_selections s join workspaces w on w.id=s.workspace_id and w.principal_id=s.principal_id where s.principal_id=$1 and w.forgotten=0";
    Ok({
        let pool = database.pool();
        sqlx::query_scalar(query)
            .bind(principal_id)
            .fetch_optional(pool)
            .await?
    })
}

/// `(path, device, inode)` for a workspace owned by the principal.
pub async fn workspace_identity(
    database: &Database,
    principal_id: &str,
    id: &str,
) -> anyhow::Result<Option<(String, String, String)>> {
    let query = "select path,device,inode from workspaces where principal_id=$1 and id=$2";
    Ok({
        let pool = database.pool();
        sqlx::query_as(query)
            .bind(principal_id)
            .bind(id)
            .fetch_optional(pool)
            .await?
    })
}

/// `project_owners` and `project_directories`; `workspaces` is created by
/// [`migrate_workspaces`], which the caller runs first.
pub async fn migrate(database: &Database) -> anyhow::Result<()> {
    for query in [
        "create table if not exists project_owners(project_id bigint primary key references projects(id) on delete cascade, principal_id text not null)",
        "create table if not exists project_directories(principal_id text not null, project_id bigint not null references projects(id) on delete cascade, directory_id text not null references workspaces(id), primary key(principal_id,project_id), unique(principal_id,directory_id))",
    ] {
        {
            let pool = database.pool();
                sqlx::query(query).execute(pool).await?;
        }
    }
    Ok(())
}

#[cfg(any(test, feature = "test-support"))]
pub async fn create_project(
    database: &Database,
    title: &str,
    location: Option<&str>,
) -> anyhow::Result<i64> {
    let mut tx = database.write_transaction().await?;
    let id = create_project_in(&mut tx, title, location).await?;
    tx.commit().await?;
    Ok(id)
}

/// Insert an administrator-shared project and announce it after commit.
pub(crate) async fn create_project_in(
    tx: &mut Transaction<'_>,
    title: &str,
    location: Option<&str>,
) -> anyhow::Result<i64> {
    let id = sqlx::query("insert into projects(title,location) values($1,$2)")
        .bind(title)
        .bind(location)
        .execute(&mut **tx.transaction_mut())
        .await?
        .last_insert_rowid();
    let principals: Vec<String> = sqlx::query_scalar("select u.id from users u where u.enabled=true and u.role='admin' and exists(select 1 from projects p left join project_owners o on o.project_id=p.id where p.id=$1 and (o.principal_id is null or o.principal_id=u.id))")
        .bind(id)
        .fetch_all(&mut **tx.transaction_mut())
        .await?;
    for principal in principals {
        tx.publish(
            &principal,
            AppEvent::DataChanged {
                domain: ChangeDomain::Sidebar,
            },
        );
    }
    Ok(id)
}

#[cfg(test)]
pub(crate) async fn list_sidebar_projects(
    database: &Database,
) -> anyhow::Result<Vec<StoredProject>> {
    let query = "select id,title,location,made_by from projects where forgotten=0 order by updated_at desc,id desc limit 100";
    let rows: Vec<(i64, String, Option<String>, Option<String>)> = {
        let pool = database.pool();
        sqlx::query_as(query).fetch_all(pool).await?
    };
    Ok(rows
        .into_iter()
        .map(|(id, title, location, made_by)| StoredProject {
            id,
            title,
            location,
            made_by,
        })
        .collect())
}

/// Administrator-shared projects plus the principal's own; another principal's
/// private project paths are never disclosed.
pub async fn list_authorized(
    database: &Database,
    principal_id: &str,
) -> anyhow::Result<Vec<StoredProject>> {
    let query = "select p.id,p.title,p.location,p.made_by from projects p left join project_owners o on o.project_id=p.id where p.forgotten=0 and (o.principal_id is null or o.principal_id=$1) order by p.updated_at desc,p.id desc";
    let rows: Vec<(i64, String, Option<String>, Option<String>)> = {
        let pool = database.pool();
        sqlx::query_as(query)
            .bind(principal_id)
            .fetch_all(pool)
            .await?
    };
    Ok(rows
        .into_iter()
        .map(|(id, title, location, made_by)| StoredProject {
            id,
            title,
            location,
            made_by,
        })
        .collect())
}

#[derive(sqlx::FromRow)]
pub(crate) struct SkillDirectory {
    pub directory_id: String,
    pub project_id: Option<i64>,
    pub path: String,
    pub device: String,
    pub inode: String,
}

/// The current or next registered grant and one lookahead, in cursor order.
pub(crate) async fn skill_directories(
    database: &Database,
    principal: &str,
    at_or_after: &str,
) -> anyhow::Result<Vec<SkillDirectory>> {
    let pool = database.pool();
    Ok(sqlx::query_as(
        "select w.id as directory_id,d.project_id,w.path,w.device,w.inode
         from workspaces w
         join users u on u.id=w.principal_id and u.enabled=true and u.role='admin'
         left join project_directories d on d.directory_id=w.id and d.principal_id=w.principal_id
         left join project_owners o on o.project_id=d.project_id
         left join projects p on p.id=d.project_id
         where w.principal_id=$1 and w.id >= $2 and w.forgotten=0
           and (p.id is null or p.forgotten=0)
           and (o.principal_id is null or o.principal_id=$1)
           and not exists(select 1 from scratch_folders s where s.workspace_id=w.id)
         order by w.id limit 2",
    )
    .bind(principal)
    .bind(at_or_after)
    .fetch_all(pool)
    .await?)
}

/// `(directory_id, project_id)` links owned by the principal.
pub(crate) async fn directory_links(
    database: &Database,
    principal_id: &str,
) -> anyhow::Result<Vec<(String, i64)>> {
    let query = "select directory_id,project_id from project_directories where principal_id=$1";
    Ok({
        let pool = database.pool();
        sqlx::query_as(query)
            .bind(principal_id)
            .fetch_all(pool)
            .await?
    })
}

/// Project choices with their registered directory, for automatic selection.
pub async fn choices(
    database: &Database,
    principal_id: &str,
    id: Option<i64>,
) -> anyhow::Result<Vec<ProjectSelection>> {
    let query = "select p.id,substr(p.title,1,256),substr(p.location,1,4096),p.made_by,w.id,w.label,w.path from projects p left join project_owners o on o.project_id=p.id left join project_directories d on d.project_id=p.id and d.principal_id=$1 left join workspaces w on w.id=d.directory_id and w.principal_id=$1 where (o.principal_id is null or o.principal_id=$1) and p.id=coalesce($2,p.id) and ($2 is not null or p.forgotten=0) order by p.id";
    let rows: Vec<(
        i64,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    )> = {
        let pool = database.pool();
        sqlx::query_as(query)
            .bind(principal_id)
            .bind(id)
            .fetch_all(pool)
            .await?
    };
    Ok(rows
        .into_iter()
        .map(
            |(id, title, location, made_by, directory, label, path)| ProjectSelection {
                record: Some(StoredProject {
                    made_by,
                    id,
                    title,
                    location,
                }),
                directory: match (directory, label, path) {
                    (Some(directory), Some(label), Some(path)) => {
                        Some(kanto_contracts::projects::ProjectDirectory {
                            id: directory,
                            label,
                            path,
                            record_id: Some(id),
                        })
                    }
                    _ => None,
                },
            },
        )
        .collect())
}

/// Whether the chat still uses this directory. None means the caller or project isn't authorized.
#[cfg(target_os = "linux")]
pub(crate) async fn chat_directory_matches(
    database: &Database,
    principal_id: &str,
    chat_id: i64,
    directory_id: &str,
) -> anyhow::Result<Option<bool>> {
    Ok(sqlx::query_scalar(
        "select exists(
             select 1 from project_directories d
             join workspaces w on w.id=d.directory_id and w.principal_id=d.principal_id
             where d.project_id=p.id and d.principal_id=u.id and w.id=$3
         )
         from users u
         left join chats c on c.id=$2
         left join projects p on p.id=c.project_id
         left join project_owners o on o.project_id=p.id
         where u.id=$1 and u.enabled=true and u.role='admin'
           and (c.project_id is null or (p.id is not null and (o.principal_id is null or o.principal_id=u.id)))",
    )
    .bind(principal_id)
    .bind(chat_id)
    .bind(directory_id)
    .fetch_optional(database.pool())
    .await?)
}

/// The project a principal's directory link already points at.
pub async fn linked_project(
    tx: &mut Transaction<'_>,
    principal_id: &str,
    directory_id: &str,
) -> anyhow::Result<Option<i64>> {
    with_transaction!(tx, |conn| Ok(sqlx::query_scalar(
        "select project_id from project_directories where principal_id=$1 and directory_id=$2",
    )
    .bind(principal_id)
    .bind(directory_id)
    .fetch_optional(&mut **conn)
    .await?))
}

/// Insert a project and its owner in one step.
pub async fn create_owned_project(
    tx: &mut Transaction<'_>,
    title: &str,
    location: &str,
    principal_id: &str,
) -> anyhow::Result<i64> {
    let insert = "insert into projects(title,location) values($1,$2)";
    let owner = "insert into project_owners(project_id,principal_id) values($1,$2)";
    let id = {
        let conn = tx.transaction_mut();
        let id = sqlx::query(insert)
            .bind(title)
            .bind(location)
            .execute(&mut **conn)
            .await?
            .last_insert_rowid();
        sqlx::query(owner)
            .bind(id)
            .bind(principal_id)
            .execute(&mut **conn)
            .await?;
        id
    };
    tx.publish(
        principal_id,
        AppEvent::DataChanged {
            domain: ChangeDomain::Sidebar,
        },
    );
    Ok(id)
}

/// Called only when linking a newly inserted project.
pub(crate) async fn set_created_by_run(
    tx: &mut Transaction<'_>,
    project: i64,
    principal: &str,
    run: &str,
) -> anyhow::Result<()> {
    sqlx::query(
        "update projects set made_by=(
             select b.id from agent_runs r join bots b on b.principal_id=$2
                and b.id=json_extract(r.request_json,'$.bot_id')
             where r.id=$3 and json_extract(r.request_json,'$.execution_principal')=$2)
         where id=$1 and exists(select 1 from project_owners where project_id=$1 and principal_id=$2)",
    ).bind(project).bind(principal).bind(run).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}

/// Live, owned registrations made by this saved bot.
pub(crate) async fn bot_made_directories(
    tx: &mut Transaction<'_>,
    principal: &str,
    bot: &str,
) -> anyhow::Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "select w.id from projects p
         join project_owners o on o.project_id=p.id and o.principal_id=$1
         join project_directories d on d.project_id=p.id and d.principal_id=o.principal_id
         join workspaces w on w.id=d.directory_id and w.principal_id=o.principal_id
         join bots b on b.id=p.made_by and b.principal_id=o.principal_id
         join users u on u.id=o.principal_id and u.enabled=true and u.role='admin'
         where p.forgotten=0 and w.forgotten=0 and b.id=$2
           and not exists(select 1 from scratch_folders s where s.workspace_id=w.id)
         order by w.id",
    )
    .bind(principal)
    .bind(bot)
    .fetch_all(&mut **tx.transaction_mut())
    .await?)
}

pub(super) async fn owned_bot_projects(
    tx: &mut Transaction<'_>,
    principal: &str,
    bot: &str,
) -> anyhow::Result<Vec<SavedProjectIdentity>> {
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "select p.id,d.directory_id from projects p
         join project_owners o on o.project_id=p.id and o.principal_id=$1
         join project_directories d on d.project_id=p.id and d.principal_id=o.principal_id
         where p.forgotten=0 and p.made_by=$2 order by p.id",
    )
    .bind(principal)
    .bind(bot)
    .fetch_all(&mut **tx.transaction_mut())
    .await?;
    Ok(rows
        .into_iter()
        .map(|(project_id, directory_id)| SavedProjectIdentity {
            project_id,
            directory_id,
        })
        .collect())
}

/// Compare and set both sides of an owned link without changing any references.
pub(crate) async fn forget_owned_project(
    tx: &mut Transaction<'_>,
    principal: &str,
    project: &SavedProjectIdentity,
) -> anyhow::Result<Option<bool>> {
    let conn = tx.transaction_mut();
    let flags: Option<(i64, i64)> = sqlx::query_as(
        "select p.forgotten,w.forgotten from projects p
         join project_owners o on o.project_id=p.id and o.principal_id=$2
         join project_directories d on d.project_id=p.id and d.principal_id=o.principal_id
         join workspaces w on w.id=d.directory_id and w.principal_id=d.principal_id
         join users u on u.id=d.principal_id and u.enabled=true and u.role='admin'
         where p.id=$1 and w.id=$3",
    )
    .bind(project.project_id)
    .bind(principal)
    .bind(&project.directory_id)
    .fetch_optional(&mut **conn)
    .await?;
    match flags {
        Some((1, 1)) => return Ok(Some(false)),
        Some((0, 0)) => {}
        _ => return Ok(None),
    }
    sqlx::query("update projects set forgotten=1 where id=$1")
        .bind(project.project_id)
        .execute(&mut **conn)
        .await?;
    sqlx::query("update workspaces set forgotten=1 where id=$1 and principal_id=$2")
        .bind(&project.directory_id)
        .bind(principal)
        .execute(&mut **conn)
        .await?;
    sqlx::query("delete from workspace_selections where principal_id=$1 and workspace_id=$2")
        .bind(principal)
        .bind(&project.directory_id)
        .execute(&mut **conn)
        .await?;
    remembered_access::forget(tx, principal, &project.directory_id).await?;
    Ok(Some(true))
}

/// Change the canonical path of the exact owned physical directory, retaining its grants.
pub(crate) async fn relocate_owned_project(
    tx: &mut Transaction<'_>,
    principal: &str,
    request: &kanto_contracts::projects::RelocateProject,
    target: &ProjectDirectory,
    device: &str,
    inode: &str,
) -> anyhow::Result<Option<ProjectSelection>> {
    let project = &request.project;
    let conn = tx.transaction_mut();
    let updated = sqlx::query(
        "update workspaces set path=$6,label=$7 where id=$1 and principal_id=$2 and path=$3 and device=$4
         and inode=$5 and forgotten=0
         and exists(select 1 from project_directories d
            join project_owners o on o.project_id=d.project_id and o.principal_id=d.principal_id
            join projects p on p.id=d.project_id and p.forgotten=0
            where d.principal_id=$2 and d.directory_id=$1 and d.project_id=$8)
         and not exists(select 1 from workspaces other where other.id<>$1 and other.principal_id=$2 and other.path=$6)",
    ).bind(&project.directory_id).bind(principal).bind(&request.expected_path)
        .bind(device).bind(inode).bind(&target.path).bind(&target.label).bind(project.project_id)
        .execute(&mut **conn).await?.rows_affected();
    if updated != 1 {
        return Ok(None);
    }
    let (title, made_by): (String, Option<String>) =
        sqlx::query_as("update projects set location=$2 where id=$1 returning title,made_by")
            .bind(project.project_id)
            .bind(&target.path)
            .fetch_one(&mut **conn)
            .await?;
    Ok(Some(ProjectSelection {
        record: Some(StoredProject {
            id: project.project_id,
            title,
            made_by,
            location: Some(target.path.clone()),
        }),
        directory: Some(ProjectDirectory {
            id: project.directory_id.clone(),
            label: target.label.clone(),
            path: target.path.clone(),
            record_id: Some(project.project_id),
        }),
    }))
}

/// Rename just the project record if the exact owned link and title still match.
pub(crate) async fn rename_owned_project(
    tx: &mut Transaction<'_>,
    principal_id: &str,
    project: &SavedProjectIdentity,
    expected_title: &str,
    title: &str,
) -> anyhow::Result<Option<ProjectSelection>> {
    let conn = tx.transaction_mut();
    let row: Option<(String, Option<String>, Option<String>)> = sqlx::query_as(
        "update projects set title=$5 where id=$1 and title=$4
           and exists(select 1 from project_owners where project_id=$1 and principal_id=$2)
           and exists(select 1 from project_directories d
                      join workspaces w on w.id=d.directory_id and w.principal_id=d.principal_id
                      join users u on u.id=d.principal_id and u.enabled=true and u.role='admin'
                      where d.project_id=$1 and d.principal_id=$2 and d.directory_id=$3)
         returning title,location,made_by",
    )
    .bind(project.project_id)
    .bind(principal_id)
    .bind(&project.directory_id)
    .bind(expected_title)
    .bind(title)
    .fetch_optional(&mut **conn)
    .await?;
    let Some((title, location, made_by)) = row else {
        return Ok(None);
    };
    let (label, path) = sqlx::query_as("select label,path from workspaces where id=$1")
        .bind(&project.directory_id)
        .fetch_one(&mut **conn)
        .await?;
    Ok(Some(ProjectSelection {
        record: Some(StoredProject {
            made_by,
            id: project.project_id,
            title,
            location,
        }),
        directory: Some(ProjectDirectory {
            id: project.directory_id.clone(),
            label,
            path,
            record_id: Some(project.project_id),
        }),
    }))
}

/// `(title, location)` of a project the principal may still use.
pub async fn authorized_project(
    tx: &mut Transaction<'_>,
    id: i64,
    principal_id: &str,
) -> anyhow::Result<Option<(String, Option<String>)>> {
    Ok(authorized_project_origin(tx, id, principal_id)
        .await?
        .map(|(title, location, _)| (title, location)))
}

pub(crate) async fn authorized_project_origin(
    tx: &mut Transaction<'_>,
    id: i64,
    principal_id: &str,
) -> anyhow::Result<Option<(String, Option<String>, Option<String>)>> {
    with_transaction!(tx, |conn| {
        Ok(
        sqlx::query_as(
            "select p.title,p.location,p.made_by from projects p left join project_owners o on o.project_id=p.id where p.id=$1 and (o.principal_id is null or o.principal_id=$2)",
        )
        .bind(id)
        .bind(principal_id)
        .fetch_optional(&mut **conn)
        .await?
    )
    })
}

pub async fn bind_directory(
    tx: &mut Transaction<'_>,
    principal_id: &str,
    project_id: i64,
    directory_id: &str,
) -> anyhow::Result<()> {
    with_transaction!(tx, |conn| {
        sqlx::query("insert into project_directories(principal_id,project_id,directory_id) values($1,$2,$3) on conflict(principal_id,project_id) do update set directory_id=excluded.directory_id")
            .bind(principal_id)
            .bind(project_id)
            .bind(directory_id)
            .execute(&mut **conn)
            .await?;
        Ok(())
    })
}

pub async fn set_selected_workspace(
    tx: &mut Transaction<'_>,
    principal_id: &str,
    directory_id: &str,
) -> anyhow::Result<()> {
    with_transaction!(tx, |conn| {
        let changed = sqlx::query("insert into workspace_selections(principal_id,workspace_id)
            select $1,$2 where exists(select 1 from workspaces where id=$2 and principal_id=$1 and forgotten=0)
            on conflict(principal_id) do update set workspace_id=excluded.workspace_id")
            .bind(principal_id)
            .bind(directory_id)
            .execute(&mut **conn)
            .await?.rows_affected();
        anyhow::ensure!(changed == 1, "The project is no longer in the list.");
        Ok(())
    })
}

pub async fn clear_selected_workspace(
    tx: &mut Transaction<'_>,
    principal_id: &str,
) -> anyhow::Result<()> {
    with_transaction!(tx, |conn| {
        sqlx::query("delete from workspace_selections where principal_id=$1")
            .bind(principal_id)
            .execute(&mut **conn)
            .await?;
        Ok(())
    })
}

/// The saved secret names of a project record. Unreadable or missing lists read
/// as empty, so no saved secret becomes usable by accident.
pub async fn secret_names(
    database: &Database,
    project_id: i64,
    principal: &str,
    directory: &str,
) -> anyhow::Result<Vec<String>> {
    let raw: Option<String> = sqlx::query_scalar("select secrets from projects where id=$1")
        .bind(project_id)
        .fetch_optional(database.pool())
        .await?;
    let mut names: Vec<String> = raw
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    let grants: Vec<String> = sqlx::query_scalar(
        "select s.definition from named_secret_project_grants g
        join named_secrets s on s.id=g.secret_id and s.principal_id=$1
        join workspaces w on w.id=g.workspace_id and w.principal_id=$1 and w.forgotten=0
        join project_directories d on d.directory_id=w.id and d.principal_id=$1 and d.project_id=$3
        join projects p on p.id=d.project_id and p.forgotten=0
        join project_owners o on o.project_id=p.id and o.principal_id=$1
        where g.workspace_id=$2 and s.project_id is null and not s.deleted and not s.revoked
        order by s.id",
    )
    .bind(principal)
    .bind(directory)
    .bind(project_id)
    .fetch_all(database.pool())
    .await?;
    let shell = kanto_contracts::secrets::SecretConsumer::shell();
    for definition in grants {
        let definition: kanto_contracts::secrets::SecretDefinition =
            serde_json::from_str(&definition)?;
        if definition.owner == kanto_contracts::secrets::SecretOwner::You
            && definition.consumers.contains(&shell)
            && !names.contains(&definition.name)
        {
            names.push(definition.name);
        }
    }
    Ok(names)
}

pub(crate) mod chat_workspace;
pub(crate) mod remembered_access;
