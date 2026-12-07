use crate::storage::db::Transaction;
use kanto_contracts::device_profile::{BrowserDeviceProfile, SaveBrowserDeviceProfile};

type Row = (i64, String, Option<String>);

fn profile((revision, name, picture): Row) -> BrowserDeviceProfile {
    BrowserDeviceProfile {
        revision,
        name,
        picture,
    }
}

pub(crate) async fn read_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    device: &str,
) -> anyhow::Result<BrowserDeviceProfile> {
    let row = sqlx::query_as::<_, Row>(
        "select revision,name,picture from browser_device_profiles
         where principal_id=$1 and device_key=$2",
    )
    .bind(principal)
    .bind(device)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?;
    Ok(row.map(profile).unwrap_or_default())
}

pub(crate) async fn save_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    request: SaveBrowserDeviceProfile,
) -> anyhow::Result<Option<BrowserDeviceProfile>> {
    let sql = if request.expected_revision == 0 {
        "insert into browser_device_profiles(principal_id,device_key,name,picture,revision)
         select $1,$2,$3,$4,1 where $5=0
         on conflict(principal_id,device_key) do nothing returning revision,name,picture"
    } else {
        "update browser_device_profiles set name=$3,picture=$4,revision=revision+1
         where principal_id=$1 and device_key=$2 and revision=$5 returning revision,name,picture"
    };
    let row = sqlx::query_as::<_, Row>(sql)
        .bind(principal)
        .bind(request.device_key)
        .bind(request.name)
        .bind(request.picture)
        .bind(request.expected_revision)
        .fetch_optional(&mut **tx.transaction_mut())
        .await?;
    Ok(row.map(profile))
}
