//! Browser profile records: the owner's grant for each profile, and the downloads an
//! owner has not yet kept as attachments. The browser domain decides what a grant allows,
//! who may change it and what a save means; this module only reads and writes the rows.
use crate::storage::db::{Database, Transaction};
use kanto_contracts::{
    browser::{
        BrowserAdblock, BrowserDownloadState, BrowserGrant, BrowserProfiles, SavedBrowserProfile,
        DEFAULT_PROFILE,
    },
    events::{AppEvent, ChangeDomain},
};

pub(crate) async fn initialize_profiles(database: &Database, owner: &str) -> anyhow::Result<()> {
    if sqlx::query_scalar::<_, bool>(ROSTER_EXISTS)
        .bind(owner)
        .fetch_one(database.pool())
        .await?
    {
        return Ok(());
    }
    let mut tx = database.write_transaction().await?;
    initialize_profiles_in(&mut tx, owner).await?;
    tx.commit().await
}

const ROSTER_EXISTS: &str =
    "select exists(select 1 from browser_profile_rosters where owner_id=$1)";

pub(crate) async fn initialize_profiles_in(
    tx: &mut Transaction<'_>,
    owner: &str,
) -> anyhow::Result<()> {
    if !sqlx::query_scalar::<_, bool>(ROSTER_EXISTS)
        .bind(owner)
        .fetch_one(&mut **tx.transaction_mut())
        .await?
    {
        let id = format!("p{:030x}", rand::random::<u128>() & ((1u128 << 120) - 1));
        sqlx::query(
            "insert into browser_profiles(owner_id,id,name,state) values($1,$2,'personal','live')",
        )
        .bind(owner)
        .bind(&id)
        .execute(&mut **tx.transaction_mut())
        .await?;
        sqlx::query("insert into browser_profile_rosters(owner_id,revision,default_profile) values($1,0,$2)")
            .bind(owner).bind(&id).execute(&mut **tx.transaction_mut()).await?;
    }
    Ok(())
}

pub(crate) async fn profiles_in(
    tx: &mut Transaction<'_>,
    owner: &str,
) -> anyhow::Result<BrowserProfiles> {
    let (revision, default_profile, agent_profile): (i64, String, Option<String>) = sqlx::query_as(
        "select revision, default_profile, agent_profile from browser_profile_rosters where owner_id=$1",
    ).bind(owner).fetch_one(&mut **tx.transaction_mut()).await?;
    let rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "select p.id,p.name,g.grant_level from browser_profiles p
         left join browser_profile_grants g on g.owner_id=p.owner_id and g.profile=p.id
         where p.owner_id=$1 and p.state='live' order by p.id",
    )
    .bind(owner)
    .fetch_all(&mut **tx.transaction_mut())
    .await?;
    Ok(BrowserProfiles {
        revision: u64::try_from(revision)?,
        profiles: rows
            .into_iter()
            .map(|(id, name, grant)| {
                let agent_grant = grant_from(grant, &id)?;
                Ok(SavedBrowserProfile {
                    folder_path: None,
                    id,
                    name,
                    agent_grant,
                })
            })
            .collect::<anyhow::Result<_>>()?,
        default_profile,
        agent_profile,
    })
}

const LIVE_PROFILE: &str =
    "select exists(select 1 from browser_profiles where owner_id=$1 and id=$2 and state='live')";

pub(crate) async fn live_profile(
    database: &Database,
    owner: &str,
    id: &str,
) -> anyhow::Result<bool> {
    if id == DEFAULT_PROFILE {
        return Ok(true);
    }
    Ok(sqlx::query_scalar(LIVE_PROFILE)
        .bind(owner)
        .bind(id)
        .fetch_one(database.pool())
        .await?)
}

pub(crate) async fn live_profile_in(
    tx: &mut Transaction<'_>,
    owner: &str,
    id: &str,
) -> anyhow::Result<bool> {
    if id == DEFAULT_PROFILE {
        return Ok(true);
    }
    Ok(sqlx::query_scalar(LIVE_PROFILE)
        .bind(owner)
        .bind(id)
        .fetch_one(&mut **tx.transaction_mut())
        .await?)
}

pub(crate) async fn enabled_owner(tx: &mut Transaction<'_>, owner: &str) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from users where id=$1 and enabled=true and role='admin')",
    )
    .bind(owner)
    .fetch_one(&mut **tx.transaction_mut())
    .await?)
}

pub(crate) async fn edit_profile(
    tx: &mut Transaction<'_>,
    owner: &str,
    id: &str,
    name: &str,
    create: bool,
) -> anyhow::Result<bool> {
    let sql = if create {
        "insert into browser_profiles(owner_id,id,name,state) select $1,$2,$3,'live' where not exists(select 1 from browser_profiles where owner_id=$1 and state='live' and lower(name)=lower($3)) on conflict do nothing"
    } else {
        "update browser_profiles set name=$3 where owner_id=$1 and id=$2 and state='live' and not exists(select 1 from browser_profiles where owner_id=$1 and id<>$2 and state='live' and lower(name)=lower($3))"
    };
    Ok(sqlx::query(sql)
        .bind(owner)
        .bind(id)
        .bind(name)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected()
        == 1)
}

pub(crate) async fn mark_profile_deleting(
    tx: &mut Transaction<'_>,
    owner: &str,
    id: &str,
) -> anyhow::Result<bool> {
    let changed = sqlx::query(
        "update browser_profiles set state='deleting' where owner_id=$1 and id=$2 and state='live'
         and not exists(select 1 from browser_downloads where owner_id=$1 and profile=$2 and state in ('downloading','ready'))",
    )
    .bind(owner)
    .bind(id)
    .execute(&mut **tx.transaction_mut())
    .await?
    .rows_affected();
    if changed == 0 {
        return Ok(false);
    }
    sqlx::query("delete from browser_profile_grants where owner_id=$1 and profile=$2")
        .bind(owner)
        .bind(id)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(true)
}

pub(crate) async fn deleting_profiles(
    database: &Database,
) -> anyhow::Result<Vec<(String, String, bool)>> {
    Ok(sqlx::query_as(
        "select p.owner_id,p.id,exists(select 1 from browser_downloads d
             where d.owner_id=p.owner_id and d.profile=p.id and (d.state in ('downloading','ready') or d.discard_pending=1))
         from browser_profiles p where p.state='deleting'",
    )
    .fetch_all(database.pool())
    .await?)
}

pub(crate) async fn deleting_profiles_for_owner(
    database: &Database,
    owner: &str,
) -> anyhow::Result<Vec<(String, bool)>> {
    Ok(sqlx::query_as("select p.id,exists(select 1 from browser_downloads d
         where d.owner_id=p.owner_id and d.profile=p.id and (d.state in ('downloading','ready') or d.discard_pending=1))
         from browser_profiles p where p.owner_id=$1 and p.state='deleting'")
        .bind(owner)
        .fetch_all(database.pool())
        .await?)
}

pub(crate) async fn finish_profile_delete(
    database: &Database,
    owner: &str,
    id: &str,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    sqlx::query("delete from browser_downloads where owner_id=$1 and profile=$2 and exists(select 1 from browser_profiles where owner_id=$1 and id=$2 and state='deleting')")
        .bind(owner).bind(id).execute(&mut **tx.transaction_mut()).await?;
    sqlx::query("update browser_profiles set state='deleted' where owner_id=$1 and id=$2 and state='deleting'")
        .bind(owner).bind(id).execute(&mut **tx.transaction_mut()).await?;
    tx.commit().await
}

pub(crate) async fn save_choices(
    tx: &mut Transaction<'_>,
    owner: &str,
    roster: &BrowserProfiles,
) -> anyhow::Result<()> {
    sqlx::query("update browser_profile_rosters set revision=revision+1,default_profile=$2,agent_profile=$3 where owner_id=$1")
        .bind(owner).bind(&roster.default_profile).bind(&roster.agent_profile)
        .execute(&mut **tx.transaction_mut()).await?;
    tx.publish(
        owner,
        AppEvent::DataChanged {
            domain: ChangeDomain::All,
        },
    );
    Ok(())
}

/// The owner's ad blocking settings. An owner who never changed them has the defaults.
pub async fn adblock(database: &Database, owner: &str) -> anyhow::Result<BrowserAdblock> {
    read_adblock(database.pool(), owner).await
}

pub(crate) async fn adblock_in(
    tx: &mut Transaction<'_>,
    owner: &str,
) -> anyhow::Result<BrowserAdblock> {
    read_adblock(&mut **tx.transaction_mut(), owner).await
}

async fn read_adblock<'e>(
    executor: impl sqlx::SqliteExecutor<'e>,
    owner: &str,
) -> anyhow::Result<BrowserAdblock> {
    let stored: Option<(i64, String)> =
        sqlx::query_as("select revision,settings from browser_adblock where owner_id=$1")
            .bind(owner)
            .fetch_optional(executor)
            .await?;
    let Some((revision, settings)) = stored else {
        return Ok(BrowserAdblock::default());
    };
    let mut settings: BrowserAdblock = serde_json::from_str(&settings)?;
    settings.revision = u64::try_from(revision)?;
    anyhow::ensure!(
        settings.is_valid(),
        "Stored ad blocking settings are out of bounds."
    );
    Ok(settings)
}

/// Saves the settings as the next revision.
pub(crate) async fn save_adblock_in(
    tx: &mut Transaction<'_>,
    owner: &str,
    settings: &BrowserAdblock,
) -> anyhow::Result<u64> {
    let revision = settings.revision + 1;
    let mut stored = settings.clone();
    stored.revision = 0;
    sqlx::query(
        "insert into browser_adblock(owner_id,revision,settings) values($1,$2,$3)
         on conflict(owner_id) do update set revision=excluded.revision,settings=excluded.settings",
    )
    .bind(owner)
    .bind(i64::try_from(revision)?)
    .bind(serde_json::to_string(&stored)?)
    .execute(&mut **tx.transaction_mut())
    .await?;
    tx.publish(
        owner,
        AppEvent::DataChanged {
            domain: ChangeDomain::All,
        },
    );
    Ok(revision)
}

/// The owner's grant for one profile. A missing row grants nothing.
pub async fn profile_grant(
    database: &Database,
    owner: &str,
    profile: &str,
) -> anyhow::Result<BrowserGrant> {
    read_profile_grant(database.pool(), owner, profile).await
}

/// The same grant, read inside the caller's write transaction.
pub async fn profile_grant_in(
    tx: &mut Transaction<'_>,
    owner: &str,
    profile: &str,
) -> anyhow::Result<BrowserGrant> {
    read_profile_grant(&mut **tx.transaction_mut(), owner, profile).await
}

async fn read_profile_grant<'e>(
    executor: impl sqlx::SqliteExecutor<'e>,
    owner: &str,
    profile: &str,
) -> anyhow::Result<BrowserGrant> {
    let stored: Option<String> = sqlx::query_scalar(
        "select grant_level from browser_profile_grants where owner_id=$1 and profile=$2",
    )
    .bind(owner)
    .bind(profile)
    .fetch_optional(executor)
    .await?;
    grant_from(stored, profile)
}

/// Only the separate sandbox has implicit access.
fn grant_from(stored: Option<String>, profile: &str) -> anyhow::Result<BrowserGrant> {
    match stored {
        None if profile == DEFAULT_PROFILE => Ok(BrowserGrant::Full),
        None => Ok(BrowserGrant::None),
        Some(value) => BrowserGrant::parse(&value)
            .ok_or_else(|| anyhow::anyhow!("Stored browser grant is not recognized.")),
    }
}

pub(crate) async fn set_profile_grant(
    tx: &mut Transaction<'_>,
    owner: &str,
    profile: &str,
    grant: BrowserGrant,
) -> anyhow::Result<()> {
    sqlx::query(
        "insert into browser_profile_grants(owner_id,profile,grant_level,updated_at) values($1,$2,$3,$4)
         on conflict(owner_id,profile) do update set grant_level=excluded.grant_level,updated_at=excluded.updated_at",
    )
    .bind(owner)
    .bind(profile)
    .bind(grant.as_str())
    .bind(crate::storage::unix_timestamp()? as i64)
    .execute(&mut **tx.transaction_mut())
    .await?;
    tx.publish(
        owner,
        AppEvent::DataChanged {
            domain: ChangeDomain::All,
        },
    );
    Ok(())
}

/// One download record. `size` and `sha256` are set once the file is ready.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadRecord {
    pub id: String,
    pub profile: String,
    pub name: String,
    pub state: BrowserDownloadState,
    pub size: Option<u64>,
    pub sha256: Option<String>,
    pub detail: Option<String>,
    pub attachment_id: Option<String>,
}

type DownloadRow = (
    String,
    String,
    String,
    String,
    Option<i64>,
    Option<String>,
    Option<String>,
    Option<String>,
);

fn record_from_row(row: DownloadRow) -> anyhow::Result<DownloadRecord> {
    let (id, profile, name, state, size, sha256, detail, attachment_id) = row;
    let state = BrowserDownloadState::parse(&state)
        .ok_or_else(|| anyhow::anyhow!("Stored download state is not recognized."))?;
    let size = match size {
        Some(size) => Some(u64::try_from(size)?),
        None => None,
    };
    Ok(DownloadRecord {
        id,
        profile,
        name,
        state,
        size,
        sha256,
        detail,
        attachment_id,
    })
}

/// Records a new download in progress. It is refused (false) when the owner already
/// holds `max` unsaved downloads for this profile, including pending file removals.
#[allow(clippy::too_many_arguments)]
pub async fn insert_download_in(
    tx: &mut Transaction<'_>,
    owner: &str,
    profile: &str,
    id: &str,
    run: Option<&str>,
    name: &str,
    now: i64,
    max: i64,
) -> anyhow::Result<bool> {
    let inserted = sqlx::query("insert into browser_downloads(id,owner_id,profile,run_id,name,state,created_at,updated_at) select $1,$2,$3,$4,$5,'downloading',$6,$6 where not exists(select 1 from browser_profiles where owner_id=$2 and id=$3 and state<>'live') and (select count(*) from browser_downloads where owner_id=$2 and profile=$3 and (state in ('downloading','ready') or discard_pending=1))<$7")
        .bind(id)
        .bind(owner)
        .bind(profile)
        .bind(run)
        .bind(name)
        .bind(now)
        .bind(max)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
    Ok(inserted == 1)
}

/// A download finished copying into the profile: downloading becomes ready.
pub async fn finish_download(
    database: &Database,
    owner: &str,
    profile: &str,
    id: &str,
    size: u64,
    sha256: &str,
    now: i64,
) -> anyhow::Result<bool> {
    let changed = sqlx::query("update browser_downloads set state='ready',size=$4,sha256=$5,updated_at=$6 where owner_id=$1 and profile=$2 and id=$3 and state='downloading'")
        .bind(owner)
        .bind(profile)
        .bind(id)
        .bind(size as i64)
        .bind(sha256)
        .bind(now)
        .execute(database.pool())
        .await?
        .rows_affected();
    Ok(changed == 1)
}

/// A download that did not finish: downloading becomes failed, with the reason kept.
pub async fn fail_download(
    database: &Database,
    owner: &str,
    profile: &str,
    id: &str,
    detail: &str,
    now: i64,
) -> anyhow::Result<bool> {
    let mut tx = database.write_transaction().await?;
    let changed = sqlx::query("update browser_downloads set state='failed',detail=$4,updated_at=$5 where owner_id=$1 and profile=$2 and id=$3 and state='downloading'")
        .bind(owner)
        .bind(profile)
        .bind(id)
        .bind(detail)
        .bind(now)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
    if changed != 0 {
        prune_download_history_in(&mut tx, owner, profile).await?;
    }
    tx.commit().await?;
    Ok(changed == 1)
}

/// A ready download whose retained file did not survive recovery.
pub(crate) async fn fail_missing_download(
    database: &Database,
    owner: &str,
    profile: &str,
    id: &str,
    detail: &str,
    now: i64,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    let changed = sqlx::query("update browser_downloads set state='failed',detail=$4,updated_at=$5 where owner_id=$1 and profile=$2 and id=$3 and state='ready'")
        .bind(owner)
        .bind(profile)
        .bind(id)
        .bind(detail)
        .bind(now)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
    if changed != 0 {
        prune_download_history_in(&mut tx, owner, profile).await?;
    }
    tx.commit().await
}

/// Fails every download of the profile still in progress. Used when the browser stops or
/// restarts, because a download in progress cannot be resumed.
pub async fn fail_downloads_in_progress(
    database: &Database,
    owner: &str,
    profile: &str,
    detail: &str,
    now: i64,
) -> anyhow::Result<u64> {
    let mut tx = database.write_transaction().await?;
    let changed = sqlx::query("update browser_downloads set state='failed',detail=$3,updated_at=$4 where owner_id=$1 and profile=$2 and state='downloading'")
        .bind(owner)
        .bind(profile)
        .bind(detail)
        .bind(now)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
    prune_download_history_in(&mut tx, owner, profile).await?;
    tx.commit().await?;
    Ok(changed)
}

/// A restarted daemon cannot resume any browser download.
pub async fn fail_interrupted_downloads(database: &Database, detail: &str) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    sqlx::query("update browser_downloads set state='failed',detail=$1,updated_at=$2 where state='downloading'")
        .bind(detail)
        .bind(crate::storage::unix_timestamp()? as i64)
        .execute(&mut **tx.transaction_mut())
        .await?;
    sqlx::query("delete from browser_downloads where state='failed' and discard_pending=0 and id in (
            select id from (
                select id,row_number() over (partition by owner_id,profile order by updated_at desc,id desc) as position
                from browser_downloads where state in ('failed','saved') and discard_pending=0
            ) where position > $1
        )")
        .bind(DOWNLOAD_HISTORY_LIMIT)
        .execute(&mut **tx.transaction_mut())
        .await?;
    tx.commit().await
}

pub async fn download(
    database: &Database,
    owner: &str,
    profile: &str,
    id: &str,
) -> anyhow::Result<Option<DownloadRecord>> {
    read_download(database.pool(), owner, profile, id).await
}

/// The same record, read inside the caller's write transaction.
pub async fn download_in(
    tx: &mut Transaction<'_>,
    owner: &str,
    profile: &str,
    id: &str,
) -> anyhow::Result<Option<DownloadRecord>> {
    read_download(&mut **tx.transaction_mut(), owner, profile, id).await
}

async fn read_download<'e>(
    executor: impl sqlx::SqliteExecutor<'e>,
    owner: &str,
    profile: &str,
    id: &str,
) -> anyhow::Result<Option<DownloadRecord>> {
    let row: Option<DownloadRow> = sqlx::query_as("select id,profile,name,state,size,sha256,detail,attachment_id from browser_downloads where owner_id=$1 and profile=$2 and id=$3")
    .bind(owner)
    .bind(profile)
    .bind(id)
    .fetch_optional(executor)
    .await?;
    row.map(record_from_row).transpose()
}

const DOWNLOAD_HISTORY_LIMIT: i64 = 64;

/// Keep only visible failures. Saved records remain for as long as their attachments
/// exist, so a retry of an old save cannot lose its mapping.
async fn prune_download_history_in(
    tx: &mut Transaction<'_>,
    owner: &str,
    profile: &str,
) -> anyhow::Result<()> {
    sqlx::query("delete from browser_downloads where owner_id=$1 and profile=$2 and state='failed' and discard_pending=0
        and (updated_at,id) <= (
            select updated_at,id from browser_downloads where owner_id=$1 and profile=$2
            and state in ('failed','saved') and discard_pending=0
            order by updated_at desc,id desc limit 1 offset $3
        )")
        .bind(owner)
        .bind(profile)
        .bind(DOWNLOAD_HISTORY_LIMIT)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

/// The profile's downloads: unsaved ones and pending discards first, then at most
/// 64 failed or saved ones. Each part is newest first. One statement keeps both
/// parts from one snapshot.
pub async fn list_downloads(
    database: &Database,
    owner: &str,
    profile: &str,
) -> anyhow::Result<Vec<DownloadRecord>> {
    let rows: Vec<DownloadRow> = sqlx::query_as(
        "with finished as (
             select id,profile,name,state,size,sha256,detail,attachment_id,updated_at
             from browser_downloads
             where owner_id=$1 and profile=$2 and state in ('failed','saved') and discard_pending=0
             order by updated_at desc,id desc limit $3
         )
         select id,profile,name,state,size,sha256,detail,attachment_id from (
             select id,profile,name,state,size,sha256,detail,attachment_id,updated_at,0 as finished
             from browser_downloads where owner_id=$1 and profile=$2 and (state in ('downloading','ready') or discard_pending=1)
             union all
             select id,profile,name,state,size,sha256,detail,attachment_id,updated_at,1 from finished
         )
         order by finished,updated_at desc,id desc",
    )
    .bind(owner)
    .bind(profile)
    .bind(DOWNLOAD_HISTORY_LIMIT)
    .fetch_all(database.pool())
    .await?;
    rows.into_iter().map(record_from_row).collect()
}

/// Owner files left behind by an old roster or an interrupted profile deletion.
pub(crate) async fn unlisted_ready_downloads(
    database: &Database,
    owner: &str,
    profile: &str,
) -> anyhow::Result<Vec<DownloadRecord>> {
    let rows: Vec<DownloadRow> = sqlx::query_as(
        "select d.id,d.profile,d.name,d.state,d.size,d.sha256,d.detail,d.attachment_id
         from browser_downloads d
         where d.owner_id=$1 and d.profile not in ($2,$3) and d.state='ready'
         and not exists(select 1 from browser_profiles p where p.owner_id=d.owner_id
                        and p.id=d.profile and p.state='live')
         order by d.updated_at desc,d.id desc",
    )
    .bind(owner)
    .bind(profile)
    .bind(DEFAULT_PROFILE)
    .fetch_all(database.pool())
    .await?;
    rows.into_iter()
        .filter(|row| kanto_contracts::browser::valid_profile(&row.1))
        .map(record_from_row)
        .collect()
}

/// Ready downloads of the profile, for the start-up sweep that keeps only their files.
pub async fn ready_download_ids(
    database: &Database,
    owner: &str,
    profile: &str,
) -> anyhow::Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "select id from browser_downloads where owner_id=$1 and profile=$2 and state='ready'",
    )
    .bind(owner)
    .bind(profile)
    .fetch_all(database.pool())
    .await?)
}

/// Maps a ready download to the attachment it was saved as. The caller commits this
/// with the attachment row, so a saved download always has its attachment.
pub async fn mark_download_saved_in(
    tx: &mut Transaction<'_>,
    owner: &str,
    profile: &str,
    id: &str,
    attachment_id: &str,
    now: i64,
) -> anyhow::Result<bool> {
    let changed = sqlx::query("update browser_downloads set state='saved',attachment_id=$4,detail=null,updated_at=$5 where owner_id=$1 and profile=$2 and id=$3 and state='ready'")
        .bind(owner)
        .bind(profile)
        .bind(id)
        .bind(attachment_id)
        .bind(now)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
    if changed != 0 {
        prune_download_history_in(tx, owner, profile).await?;
    }
    Ok(changed == 1)
}

/// Makes an unsaved download unavailable to save before its file is removed.
pub(crate) async fn begin_discard_in(
    tx: &mut Transaction<'_>,
    owner: &str,
    profile: &str,
    id: &str,
) -> anyhow::Result<bool> {
    let changed = sqlx::query("update browser_downloads set state='failed',discard_pending=1 where owner_id=$1 and profile=$2 and id=$3 and state in ('ready','failed')")
        .bind(owner)
        .bind(profile)
        .bind(id)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
    Ok(changed == 1)
}

pub(crate) async fn pending_discards(
    database: &Database,
    owner: &str,
    profile: &str,
) -> anyhow::Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "select id from browser_downloads where owner_id=$1 and profile=$2 and discard_pending=1",
    )
    .bind(owner)
    .bind(profile)
    .fetch_all(database.pool())
    .await?)
}

/// Removes the record only after cleanup succeeds.
pub(crate) async fn finish_discard(
    database: &Database,
    owner: &str,
    profile: &str,
    id: &str,
) -> anyhow::Result<()> {
    sqlx::query("delete from browser_downloads where owner_id=$1 and profile=$2 and id=$3 and discard_pending=1")
        .bind(owner)
        .bind(profile)
        .bind(id)
        .execute(database.pool())
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::db::queries::attachments::{insert_scoped_attachment_in, BlobPointer};
    use kanto_contracts::attachments::{Attachment, StoredAttachment};

    async fn database() -> Database {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::migrations::canonical::migrate(&database)
            .await
            .unwrap();
        database
    }

    #[tokio::test]
    async fn initialization_keeps_one_default_and_does_not_import_old_profile_ids() {
        let db = database().await;
        let mut tx = db.write_transaction().await.unwrap();
        set_profile_grant(&mut tx, "owner", "work", BrowserGrant::ReadOnly)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert!(start(&db, "owner", "older", &id(1), 8).await);
        initialize_profiles(&db, "owner").await.unwrap();
        let mut tx = db.transaction().await.unwrap();
        let roster = profiles_in(&mut tx, "owner").await.unwrap();
        tx.commit().await.unwrap();
        initialize_profiles(&db, "owner").await.unwrap();
        let mut tx = db.transaction().await.unwrap();
        assert_eq!(roster, profiles_in(&mut tx, "owner").await.unwrap());
        tx.commit().await.unwrap();
        assert_eq!(roster.profiles.len(), 1);
        assert_eq!(roster.profiles[0].id, roster.default_profile);
        assert_eq!(roster.profiles[0].name, "personal");
        assert_eq!(roster.profiles[0].agent_grant, BrowserGrant::None);
        assert_eq!(
            profile_grant(&db, "owner", "work").await.unwrap(),
            BrowserGrant::ReadOnly
        );
        assert!(download(&db, "owner", "older", &id(1))
            .await
            .unwrap()
            .is_some());
    }

    /// Starts one download, as the runtime does when the browser reports it.
    async fn start(database: &Database, owner: &str, profile: &str, id: &str, max: i64) -> bool {
        let mut tx = database.write_transaction().await.unwrap();
        let started = insert_download_in(&mut tx, owner, profile, id, None, "file.bin", 1, max)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        started
    }

    fn id(index: u32) -> String {
        format!("dl_{index:032x}")
    }

    #[tokio::test]
    async fn unsaved_downloads_are_capped_per_owner_and_profile() {
        let database = database().await;
        for index in 0..8 {
            assert!(start(&database, "a", "sandbox", &id(index), 8).await);
        }
        assert!(!start(&database, "a", "sandbox", &id(8), 8).await);
        assert!(start(&database, "a", "work", &id(8), 8).await);
        assert!(start(&database, "b", "sandbox", &id(9), 8).await);
        // A failed download no longer occupies a slot.
        assert!(
            fail_download(&database, "a", "sandbox", &id(0), "stopped", 2)
                .await
                .unwrap()
        );
        assert!(start(&database, "a", "sandbox", &id(10), 8).await);
    }

    #[tokio::test]
    async fn only_unsaved_finished_downloads_can_be_deleted() {
        let database = database().await;
        assert!(start(&database, "a", "sandbox", &id(1), 8).await);
        let mut tx = database.write_transaction().await.unwrap();
        assert!(!begin_discard_in(&mut tx, "a", "sandbox", &id(1))
            .await
            .unwrap());
        tx.commit().await.unwrap();
        assert!(
            finish_download(&database, "a", "sandbox", &id(1), 4, &"ab".repeat(32), 2)
                .await
                .unwrap()
        );
        let mut tx = database.write_transaction().await.unwrap();
        assert!(!begin_discard_in(&mut tx, "b", "sandbox", &id(1))
            .await
            .unwrap());
        assert!(begin_discard_in(&mut tx, "a", "sandbox", &id(1))
            .await
            .unwrap());
        tx.commit().await.unwrap();
        let pending = download(&database, "a", "sandbox", &id(1))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(pending.state, BrowserDownloadState::Failed);
        finish_discard(&database, "a", "sandbox", &id(1))
            .await
            .unwrap();
        assert!(download(&database, "a", "sandbox", &id(1))
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn a_saved_download_maps_to_exactly_one_attachment() {
        let database = database().await;
        assert!(start(&database, "a", "sandbox", &id(2), 8).await);
        assert!(
            finish_download(&database, "a", "sandbox", &id(2), 4, &"ab".repeat(32), 2)
                .await
                .unwrap()
        );
        let attachment = Attachment {
            file: StoredAttachment {
                id: "att_saved".into(),
                name: "file.bin".into(),
                content_type: "application/octet-stream".into(),
                size: 4,
            },
            project_directory_id: "dir-a".into(),
            chat_id: None,
            sha256: "ab".repeat(32),
            retired: false,
        };
        let mut tx = database.write_transaction().await.unwrap();
        insert_scoped_attachment_in(
            &mut tx,
            "a",
            &attachment,
            BlobPointer {
                backend_id: "",
                object_key: "",
                stored_size: 0,
            },
            None,
        )
        .await
        .unwrap();
        assert!(
            mark_download_saved_in(&mut tx, "a", "sandbox", &id(2), "att_saved", 3)
                .await
                .unwrap()
        );
        assert!(
            !mark_download_saved_in(&mut tx, "a", "sandbox", &id(2), "att_saved", 4)
                .await
                .unwrap()
        );
        tx.commit().await.unwrap();
        let saved = download(&database, "a", "sandbox", &id(2))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(saved.state, BrowserDownloadState::Saved);
        assert_eq!(saved.attachment_id.as_deref(), Some("att_saved"));
    }

    #[tokio::test]
    async fn listing_puts_unsaved_downloads_first_and_is_bounded() {
        let database = database().await;
        for index in 0..70 {
            assert!(start(&database, "a", "sandbox", &id(index), 8).await);
            // Each failure is later than the last, so recency order is exact.
            fail_download(
                &database,
                "a",
                "sandbox",
                &id(index),
                "stopped",
                2 + i64::from(index),
            )
            .await
            .unwrap();
        }
        let listed = list_downloads(&database, "a", "sandbox").await.unwrap();
        assert_eq!(listed.len(), 64);
        assert!(download(&database, "a", "sandbox", &id(5))
            .await
            .unwrap()
            .is_none());
        assert_eq!(listed[0].id, id(69));
        assert_eq!(listed[63].id, id(6));
        assert!(listed
            .iter()
            .all(|record| record.state == BrowserDownloadState::Failed));
    }

    #[tokio::test]
    async fn a_ready_download_stays_listed_ahead_of_newer_failures() {
        let database = database().await;
        assert!(start(&database, "a", "sandbox", &id(100), 8).await);
        assert!(
            finish_download(&database, "a", "sandbox", &id(100), 4, &"ab".repeat(32), 2)
                .await
                .unwrap()
        );
        for index in 0..70 {
            assert!(start(&database, "a", "sandbox", &id(index), 8).await);
            fail_download(
                &database,
                "a",
                "sandbox",
                &id(index),
                "stopped",
                3 + i64::from(index),
            )
            .await
            .unwrap();
        }
        let listed = list_downloads(&database, "a", "sandbox").await.unwrap();
        assert_eq!(listed.len(), 65);
        assert_eq!(listed[0].id, id(100));
        assert_eq!(listed[0].state, BrowserDownloadState::Ready);
        assert_eq!(listed[64].id, id(6));
    }

    #[tokio::test]
    async fn a_grant_read_in_the_writer_is_the_stored_grant() {
        let database = database().await;
        let mut tx = database.write_transaction().await.unwrap();
        set_profile_grant(&mut tx, "a", "work", BrowserGrant::ReadOnly)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let mut tx = database.write_transaction().await.unwrap();
        assert_eq!(
            profile_grant_in(&mut tx, "a", "work").await.unwrap(),
            BrowserGrant::ReadOnly
        );
        assert_eq!(
            profile_grant_in(&mut tx, "a", "other").await.unwrap(),
            BrowserGrant::None
        );
        assert_eq!(
            profile_grant_in(&mut tx, "b", "work").await.unwrap(),
            BrowserGrant::None
        );
        assert_eq!(
            profile_grant_in(&mut tx, "a", DEFAULT_PROFILE)
                .await
                .unwrap(),
            BrowserGrant::Full
        );
        tx.commit().await.unwrap();
    }
}
