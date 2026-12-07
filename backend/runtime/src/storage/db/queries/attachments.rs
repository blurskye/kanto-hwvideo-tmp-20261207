//! Attachment and attachment-scope SQL. One owner for these tables: metadata,
//! principal/project scoping and retirement.
use crate::attachments::Failure;
use crate::storage::db::{Database, Transaction};
use anyhow::ensure;
use kanto_contracts::{
    attachments::{Attachment, StoredAttachment, ATTACHMENT_PAGE_ROWS},
    events::{AppEvent, ChangeDomain},
};

/// Blob coordinates for an immutable attachment body. Stored by reference; this
/// module never touches blob bytes.
#[derive(Debug, Clone, Copy)]
pub struct BlobPointer<'a> {
    pub backend_id: &'a str,
    pub object_key: &'a str,
    pub stored_size: u64,
}

pub async fn migrate_attachments(database: &Database) -> anyhow::Result<()> {
    if !crate::storage::db::migrations::applied(database, 5).await? {
        let statement = "create table if not exists attachments(id text primary key,name text not null,content_type text not null,original_size integer not null,compressed_data blob not null,storage_backend text,object_key text,compression text,compressed_size integer,created_at text not null default current_timestamp)";
        sqlx::query(statement).execute(database.pool()).await?;
        crate::storage::db::migrations::record(database, 5, "attachments").await?;
    }
    let mut tx = database.write_transaction().await?;
    for (column, statement) in [
        (
            "storage_backend",
            "alter table attachments add column storage_backend text",
        ),
        (
            "object_key",
            "alter table attachments add column object_key text",
        ),
        (
            "compression",
            "alter table attachments add column compression text",
        ),
        (
            "compressed_size",
            "alter table attachments add column compressed_size integer",
        ),
    ] {
        crate::storage::db::migrations::bookkeeping::add_column(
            &mut tx,
            "attachments",
            column,
            statement,
        )
        .await?;
    }
    tx.commit().await
}

/// Upgrades existing scopes for run provenance and indexed Saved pagination.
pub async fn migrate_attachment_scopes(database: &Database) -> anyhow::Result<()> {
    let statement = "create table if not exists attachment_scopes(id text primary key references attachments(id),principal_id text not null,workspace_id text not null,chat_id bigint,sha256 text not null,retired integer not null default 0,run_id text,created_at text not null default '')";
    let mut tx = database.write_transaction().await?;
    sqlx::query(statement)
        .execute(&mut **tx.transaction_mut())
        .await?;
    crate::storage::db::migrations::bookkeeping::add_column(
        &mut tx,
        "attachment_scopes",
        "run_id",
        "alter table attachment_scopes add column run_id text",
    )
    .await?;
    let has_created_at: bool = sqlx::query_scalar(
        "select exists(select 1 from pragma_table_info('attachment_scopes') where name='created_at')",
    )
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    if !has_created_at {
        crate::storage::db::migrations::bookkeeping::add_column(
            &mut tx,
            "attachment_scopes",
            "created_at",
            "alter table attachment_scopes add column created_at text not null default ''",
        )
        .await?;
        sqlx::query("update attachment_scopes set created_at=(select created_at from attachments where id=attachment_scopes.id) where exists(select 1 from attachments where id=attachment_scopes.id)")
            .execute(&mut **tx.transaction_mut())
            .await?;
    }
    sqlx::query("create index if not exists attachment_scopes_saved on attachment_scopes(principal_id,workspace_id,created_at desc,id desc) where retired=0")
        .execute(&mut **tx.transaction_mut())
        .await?;
    tx.commit().await
}

/// Publishes immutable metadata and its principal/project scope in the caller's
/// transaction. With `run`, the scope records the run's root as its producer, and the
/// insert succeeds only when that run belongs to the same principal and project.
pub async fn insert_scoped_attachment_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    attachment: &Attachment,
    blob: BlobPointer<'_>,
    run: Option<&str>,
) -> anyhow::Result<()> {
    let meta = "insert into attachments(id,name,content_type,original_size,compressed_data,storage_backend,object_key,compression,compressed_size) values($1,$2,$3,$4,$5,$6,$7,'zstd',$8)";
    sqlx::query(meta)
        .bind(&attachment.file.id)
        .bind(&attachment.file.name)
        .bind(&attachment.file.content_type)
        .bind(attachment.file.size as i64)
        .bind(&[] as &[u8])
        .bind(blob.backend_id)
        .bind(blob.object_key)
        .bind(blob.stored_size as i64)
        .execute(&mut **tx.transaction_mut())
        .await?;
    let inserted = match run {
        None => sqlx::query("insert into attachment_scopes(id,principal_id,workspace_id,chat_id,sha256,created_at) values($1,$2,$3,$4,$5,strftime('%Y-%m-%d %H:%M:%f','now'))")
            .bind(&attachment.file.id)
            .bind(principal)
            .bind(&attachment.project_directory_id)
            .bind(attachment.chat_id)
            .bind(&attachment.sha256)
            .execute(&mut **tx.transaction_mut())
            .await?
            .rows_affected(),
        Some(run) => sqlx::query("insert into attachment_scopes(id,principal_id,workspace_id,chat_id,sha256,run_id,created_at) select $1,$2,$3,$4,$5,coalesce(r.root_run_id,r.id),strftime('%Y-%m-%d %H:%M:%f','now') from agent_runs r where r.id=$6 and json_extract(r.request_json,'$.execution_principal')=$2 and json_extract(r.request_json,'$.workspace_id')=$3")
            .bind(&attachment.file.id)
            .bind(principal)
            .bind(&attachment.project_directory_id)
            .bind(attachment.chat_id)
            .bind(&attachment.sha256)
            .bind(run)
            .execute(&mut **tx.transaction_mut())
            .await?
            .rows_affected(),
    };
    ensure!(inserted == 1, Failure::Forbidden);
    publish_saved_files_changed(tx, principal);
    Ok(())
}

type ScopedRow = (String, String, String, i64, Option<i64>, String, i32);

fn scoped_from_row(project_directory: &str, row: ScopedRow) -> anyhow::Result<Attachment> {
    let (id, name, content_type, size, chat_id, sha256, retired) = row;
    ensure!(size >= 0, Failure::Invalid);
    Ok(Attachment {
        file: StoredAttachment {
            id,
            name,
            content_type,
            size: size as u64,
        },
        project_directory_id: project_directory.into(),
        chat_id,
        sha256,
        retired: retired != 0,
    })
}

pub async fn scoped_attachment(
    database: &Database,
    principal: &str,
    project_directory: &str,
    id: &str,
) -> anyhow::Result<Attachment> {
    let q = "select a.id,a.name,a.content_type,a.original_size,s.chat_id,s.sha256,s.retired from attachments a join attachment_scopes s on s.id=a.id where s.principal_id=$1 and s.workspace_id=$2 and a.id=$3";
    let row: Option<ScopedRow> = sqlx::query_as(q)
        .bind(principal)
        .bind(project_directory)
        .bind(id)
        .fetch_optional(database.pool())
        .await?;
    scoped_from_row(project_directory, row.ok_or(Failure::Forbidden)?)
}

/// The original scope of a historical attachment, only while that directory is still owned.
pub(crate) async fn historical_project(
    database: &Database,
    principal: &str,
    id: &str,
) -> anyhow::Result<String> {
    let project: Option<String> = sqlx::query_scalar(
        "select s.workspace_id from attachment_scopes s
         join workspaces w on w.id=s.workspace_id and w.principal_id=s.principal_id
         where s.principal_id=$1 and s.id=$2",
    )
    .bind(principal)
    .bind(id)
    .fetch_optional(database.pool())
    .await?;
    project.ok_or_else(|| Failure::Forbidden.into())
}

/// The selected uploads are still active in the person's current project scope.
pub(crate) async fn active_uploads_in(
    tx: &mut Transaction<'_>,
    owner: &str,
    project: &str,
    ids: &[String],
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from workspaces where principal_id=$1 and id=$2)
            and not exists(
                select 1 from json_each($3) selected where not exists(
                    select 1 from attachment_scopes s join attachments a on a.id=s.id
                    where s.principal_id=$1 and s.workspace_id=$2
                    and s.id=selected.value and s.retired=0
                )
            )",
    )
    .bind(owner)
    .bind(project)
    .bind(serde_json::to_string(ids)?)
    .fetch_one(&mut **tx.transaction_mut())
    .await?)
}

/// Load requested scopes, including retired rows so the caller can distinguish a
/// historical reference from a forbidden selection.
pub(crate) async fn owned_attachments(
    database: &Database,
    principal: &str,
    ids: &[String],
) -> anyhow::Result<std::collections::HashMap<String, Attachment>> {
    let rows: Vec<(String, String, String, String, i64, Option<i64>, String, i32)> =
        sqlx::query_as("select s.workspace_id,a.id,a.name,a.content_type,a.original_size,s.chat_id,s.sha256,s.retired from json_each($2) j join attachment_scopes s on s.id=j.value and s.principal_id=$1 join workspaces w on w.id=s.workspace_id and w.principal_id=s.principal_id join attachments a on a.id=s.id")
            .bind(principal)
            .bind(serde_json::to_string(ids)?)
            .fetch_all(database.pool())
            .await?;
    rows.into_iter()
        .map(|(project, id, name, kind, size, chat, hash, retired)| {
            let attachment =
                scoped_from_row(&project, (id, name, kind, size, chat, hash, retired))?;
            Ok((attachment.file.id.clone(), attachment))
        })
        .collect()
}

/// An attachment that the root of `run` produced in this project, by explicit id. The
/// match needs the same principal and project, so other owners and projects never match.
/// Retired rows are returned so the caller can refuse them with a clear reason.
pub async fn run_produced_attachment(
    database: &Database,
    principal: &str,
    project_directory: &str,
    run: &str,
    id: &str,
) -> anyhow::Result<Option<Attachment>> {
    let q = "select a.id,a.name,a.content_type,a.original_size,s.chat_id,s.sha256,s.retired from attachments a join attachment_scopes s on s.id=a.id where s.principal_id=$1 and s.workspace_id=$2 and a.id=$3 and s.run_id=(select coalesce(root_run_id,id) from agent_runs where id=$4)";
    let row: Option<ScopedRow> = sqlx::query_as(q)
        .bind(principal)
        .bind(project_directory)
        .bind(id)
        .bind(run)
        .fetch_optional(database.pool())
        .await?;
    row.map(|row| scoped_from_row(project_directory, row))
        .transpose()
}

/// Whether the principal still owns this project directory, read in the caller's transaction.
pub(crate) async fn directory_owned_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    project_directory: &str,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from workspaces where principal_id=$1 and id=$2)",
    )
    .bind(principal)
    .bind(project_directory)
    .fetch_one(&mut **tx.transaction_mut())
    .await?)
}

/// Whether a foreground output may join this chat when it is saved to this project
/// directory. An unbound chat is allowed, and so is a chat whose project maps to that
/// directory for this principal. A project shared with another owner, or a bot or task
/// chat of another principal, is refused, as the chat's own queries refuse them.
pub(crate) async fn chat_output_allowed(
    tx: &mut Transaction<'_>,
    principal: &str,
    chat: i64,
    project_directory: &str,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from chats c where c.id=$2 and (c.project_id is null or exists(select 1 from project_directories d join workspaces w on w.id=d.directory_id where d.project_id=c.project_id and d.directory_id=$3 and d.principal_id=$1 and w.principal_id=$1)) and not exists(select 1 from project_owners p where p.project_id=c.project_id and p.principal_id<>$1) and not exists(select 1 from chat_bots cb where cb.chat_id=c.id and not exists(select 1 from bots b where b.id=cb.bot_id and b.principal_id=$1)) and not exists(select 1 from task_executions t where t.chat_id=c.id and t.principal_id<>$1) and not exists(select 1 from task_executions t join agent_runs r on coalesce(r.root_run_id,r.id)=t.run_id where r.chat_id=c.id and t.principal_id<>$1))")
        .bind(principal).bind(chat).bind(project_directory).fetch_one(&mut **tx.transaction_mut()).await?)
}

/// A move cannot strand files already referenced by the conversation.
pub(crate) async fn chat_has_attachments_in(
    tx: &mut Transaction<'_>,
    chat: i64,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from messages where chat_id=$1 and json_array_length(attachments_json)>0) or exists(select 1 from agent_runs r,json_each(r.request_json,'$.attachment_ids') j where r.chat_id=$1)")
        .bind(chat).fetch_one(&mut **tx.transaction_mut()).await?)
}

pub async fn list_scoped_attachment_page(
    database: &Database,
    principal: &str,
    project_directory: &str,
    after: Option<&str>,
) -> anyhow::Result<Vec<Attachment>> {
    // Resolve the cursor in the same scope, including retired rows. The first-page
    // upper bound sorts after every timestamp; a foreign or missing cursor yields no page.
    let q = "select a.id,a.name,a.content_type,a.original_size,s.chat_id,s.sha256,s.retired
        from (select id,chat_id,sha256,retired,created_at from attachment_scopes
              where principal_id=$1 and workspace_id=$2 and retired=0
              and (created_at,id) < (select created_at,id from attachment_scopes
                                     where id=$3 and principal_id=$1 and workspace_id=$2
                                     union all select char(127),'' where $3 is null)
              order by created_at desc,id desc limit $4) s
        join attachments a on a.id=s.id order by s.created_at desc,s.id desc";
    let rows: Vec<ScopedRow> = sqlx::query_as(q)
        .bind(principal)
        .bind(project_directory)
        .bind(after)
        .bind(ATTACHMENT_PAGE_ROWS as i64)
        .fetch_all(database.pool())
        .await?;
    rows.into_iter()
        .map(|row| scoped_from_row(project_directory, row))
        .collect()
}

pub(crate) async fn retire_scoped_attachment_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    project_directory: &str,
    id: &str,
) -> anyhow::Result<()> {
    let q = "update attachment_scopes set retired=1 where id=$1 and principal_id=$2 and workspace_id=$3 and retired=0";
    let changed = sqlx::query(q)
        .bind(id)
        .bind(principal)
        .bind(project_directory)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
    if changed == 0 {
        let owned: bool = sqlx::query_scalar(
            "select exists(select 1 from attachment_scopes where id=$1 and principal_id=$2 and workspace_id=$3)",
        )
        .bind(id)
        .bind(principal)
        .bind(project_directory)
        .fetch_one(&mut **tx.transaction_mut())
        .await?;
        ensure!(owned, Failure::Forbidden);
    } else {
        publish_saved_files_changed(tx, principal);
    }
    // Logical retirement only: accepted manifests/history keep immutable bytes.
    Ok(())
}

fn publish_saved_files_changed(tx: &mut Transaction<'_>, principal: &str) {
    tx.publish(
        principal,
        AppEvent::DataChanged {
            domain: ChangeDomain::SavedFiles,
        },
    );
}

pub(crate) fn retained_local_object_keys(
    database: &Database,
) -> impl futures_util::Stream<Item = Result<String, sqlx::Error>> + '_ {
    // Stream rows without DISTINCT so SQLite needn't collect all keys first.
    let q = "select object_key from attachments
             where coalesce(storage_backend,'') in ('','embedded') and object_key <> ''";
    sqlx::query_scalar::<_, String>(q).fetch(database.pool())
}

/// Payload coordinates for one attachment: name, media type, original size,
/// inline bytes (null when too large), an optional out-of-line object key, and
/// the backend that stored those bytes. Callers must not reinterpret an
/// external-backend row as a local file.
pub async fn attachment_payload_metadata(
    database: &Database,
    id: &str,
    inline_limit: i64,
) -> anyhow::Result<Option<(String, String, i64, Option<Vec<u8>>, Option<String>, String)>> {
    let q = "select name,content_type,original_size,
                   case when length(compressed_data) <= $2 then compressed_data end,
                   case when coalesce(storage_backend,'') in ('','embedded')
                        then nullif(object_key,'') else object_key end,
                   coalesce(storage_backend,'')
             from attachments where id=$1";
    Ok(sqlx::query_as(q)
        .bind(id)
        .bind(inline_limit)
        .fetch_optional(database.pool())
        .await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::db::migrations::canonical;
    use crate::storage::db::test_support::{seed_chat, Fixture};
    use serde_json::json;

    async fn database() -> Fixture {
        let fixture = Fixture::canonical().await;
        canonical::migrate(&fixture.database).await.unwrap();
        seed_chat(&fixture.database, 1).await;
        fixture
    }

    fn attachment(id: &str, project: &str) -> Attachment {
        Attachment {
            file: StoredAttachment {
                id: id.into(),
                name: "note.txt".into(),
                content_type: "text/plain".into(),
                size: 1,
            },
            project_directory_id: project.into(),
            chat_id: None,
            sha256: "ab".repeat(32),
            retired: false,
        }
    }

    /// Commits one attachment the way publication does, with an optional producing run.
    async fn publish(
        database: &Database,
        principal: &str,
        attachment: &Attachment,
        run: Option<&str>,
    ) -> anyhow::Result<()> {
        let mut tx = database.write_transaction().await?;
        insert_scoped_attachment_in(
            &mut tx,
            principal,
            attachment,
            BlobPointer {
                backend_id: "",
                object_key: "",
                stored_size: 0,
            },
            run,
        )
        .await?;
        tx.commit().await
    }

    /// A run row shaped the way admission writes it: principal and project live in the request.
    async fn run(
        database: &Database,
        id: &str,
        root: Option<&str>,
        principal: &str,
        project: &str,
    ) {
        let request =
            json!({"execution_principal": principal, "workspace_id": project}).to_string();
        sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status,phase,root_run_id) values($1,1,$2,'running','running','running',$3)")
            .bind(id)
            .bind(request)
            .bind(root)
            .execute(database.pool())
            .await
            .unwrap();
    }

    async fn seeded() -> Fixture {
        let fixture = database().await;
        // A root run with a child, an unrelated run of the same owner, and a peer's run.
        run(&fixture.database, "root", None, "owner", "dir-a").await;
        run(&fixture.database, "child", Some("root"), "owner", "dir-a").await;
        run(&fixture.database, "other", None, "owner", "dir-a").await;
        run(&fixture.database, "peer-run", None, "peer", "dir-a").await;
        fixture
    }

    #[tokio::test]
    async fn a_run_records_its_root_and_only_its_own_principal_and_project() {
        let fixture = seeded().await;
        let database = &fixture.database;
        publish(
            database,
            "owner",
            &attachment("att_child", "dir-a"),
            Some("child"),
        )
        .await
        .unwrap();
        let producer: String =
            sqlx::query_scalar("select run_id from attachment_scopes where id='att_child'")
                .fetch_one(database.pool())
                .await
                .unwrap();
        assert_eq!(producer, "root");
        assert!(publish(
            database,
            "peer",
            &attachment("att_peer", "dir-a"),
            Some("root")
        )
        .await
        .is_err());
        assert!(publish(
            database,
            "owner",
            &attachment("att_dir", "dir-b"),
            Some("root")
        )
        .await
        .is_err());
        assert!(publish(
            database,
            "owner",
            &attachment("att_none", "dir-a"),
            Some("missing")
        )
        .await
        .is_err());
    }

    #[tokio::test]
    async fn only_the_root_run_and_its_children_can_name_what_it_produced() {
        let fixture = seeded().await;
        let database = &fixture.database;
        publish(
            database,
            "owner",
            &attachment("att_out", "dir-a"),
            Some("root"),
        )
        .await
        .unwrap();
        assert!(
            run_produced_attachment(database, "owner", "dir-a", "child", "att_out")
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            run_produced_attachment(database, "owner", "dir-a", "other", "att_out")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            run_produced_attachment(database, "peer", "dir-a", "root", "att_out")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            run_produced_attachment(database, "owner", "dir-b", "root", "att_out")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            run_produced_attachment(database, "owner", "dir-a", "root", "att_missing")
                .await
                .unwrap()
                .is_none()
        );
        // A retired output is reported as retired, so the caller refuses it.
        sqlx::query("update attachment_scopes set retired=1 where id='att_out'")
            .execute(database.pool())
            .await
            .unwrap();
        let retired = run_produced_attachment(database, "owner", "dir-a", "root", "att_out")
            .await
            .unwrap()
            .unwrap();
        assert!(retired.retired);
    }

    #[tokio::test]
    async fn an_older_scope_table_gains_run_provenance_and_keeps_its_rows() {
        let fixture = Fixture::canonical().await;
        let database = &fixture.database;
        sqlx::query("create table attachments(id text primary key,created_at text not null default current_timestamp)")
            .execute(database.pool())
            .await
            .unwrap();
        sqlx::query("insert into attachments(id) values('att_old')")
            .execute(database.pool())
            .await
            .unwrap();
        sqlx::query("create table attachment_scopes(id text primary key references attachments(id),principal_id text not null,workspace_id text not null,chat_id bigint,sha256 text not null,retired integer not null default 0)")
            .execute(database.pool())
            .await
            .unwrap();
        sqlx::query("insert into attachment_scopes(id,principal_id,workspace_id,sha256) values('att_old','owner','dir-a','ab')")
            .execute(database.pool())
            .await
            .unwrap();
        migrate_attachment_scopes(database).await.unwrap();
        migrate_attachment_scopes(database).await.unwrap();
        let kept: Option<String> =
            sqlx::query_scalar("select run_id from attachment_scopes where id='att_old'")
                .fetch_one(database.pool())
                .await
                .unwrap();
        assert_eq!(kept, None);
    }
}

/// Copy immutable attachment custody into a different project's Saved library.
/// Bytes stay in the attachment store; the original scope and provenance stay
/// untouched. A deterministic destination ID makes an ACK retry idempotent.
pub(crate) async fn copy_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    request: &kanto_contracts::attachments::CopyAttachment,
    new_id: &str,
) -> anyhow::Result<Attachment> {
    ensure!(
        directory_owned_in(tx, principal, &request.source_directory_id).await?
            && directory_owned_in(tx, principal, &request.target_directory_id).await?,
        Failure::Forbidden
    );
    let target_is_project: bool = sqlx::query_scalar(
        "select not exists(select 1 from scratch_folders where workspace_id=$1)",
    )
    .bind(&request.target_directory_id)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    ensure!(target_is_project, Failure::Forbidden);
    let source: Option<ScopedRow> = sqlx::query_as("select a.id,a.name,a.content_type,a.original_size,s.chat_id,s.sha256,s.retired from attachments a join attachment_scopes s on s.id=a.id where s.principal_id=$1 and s.workspace_id=$2 and a.id=$3 and s.retired=0")
        .bind(principal).bind(&request.source_directory_id).bind(&request.id)
        .fetch_optional(&mut **tx.transaction_mut()).await?;
    let original = scoped_from_row(
        &request.source_directory_id,
        source.ok_or(Failure::Forbidden)?,
    )?;
    sqlx::query("insert or ignore into attachments(id,name,content_type,original_size,compressed_data,storage_backend,object_key,compression,compressed_size) select $2,name,content_type,original_size,compressed_data,storage_backend,object_key,compression,compressed_size from attachments where id=$1")
        .bind(&request.id).bind(new_id).execute(&mut **tx.transaction_mut()).await?;
    let changed = sqlx::query("insert into attachment_scopes(id,principal_id,workspace_id,chat_id,sha256,created_at) values($1,$2,$3,null,$4,strftime('%Y-%m-%d %H:%M:%f','now')) on conflict(id) do update set retired=0 where attachment_scopes.retired<>0 and attachment_scopes.principal_id=excluded.principal_id and attachment_scopes.workspace_id=excluded.workspace_id and attachment_scopes.sha256=excluded.sha256")
        .bind(new_id).bind(principal).bind(&request.target_directory_id).bind(&original.sha256)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    let row: Option<ScopedRow> = sqlx::query_as("select a.id,a.name,a.content_type,a.original_size,s.chat_id,s.sha256,s.retired from attachments a join attachment_scopes s on s.id=a.id where s.principal_id=$1 and s.workspace_id=$2 and a.id=$3 and s.retired=0")
        .bind(principal).bind(&request.target_directory_id).bind(new_id)
        .fetch_optional(&mut **tx.transaction_mut()).await?;
    let copied = scoped_from_row(&request.target_directory_id, row.ok_or(Failure::Forbidden)?)?;
    ensure!(
        copied.sha256 == original.sha256 && copied.file.size == original.file.size,
        Failure::Invalid
    );
    if changed == 1 {
        publish_saved_files_changed(tx, principal);
    }
    Ok(copied)
}
