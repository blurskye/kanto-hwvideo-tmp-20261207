use super::*;
use crate::storage::db::queries::conversations::sidebar;
use kanto_contracts::conversations::browse::*;

pub async fn page(
    db: &Database,
    principal: &Principal,
    request: &ChatPageRequest,
) -> Result<Option<ChatPage>> {
    anyhow::ensure!(
        principal.is_admin() && request.valid(),
        "Chat browsing is not authorized"
    );
    let needle = needle(&request.query);
    let group = group_key(&request.group);
    let cursor = request.after.clone().unwrap_or(ChatCursor {
        bucket: 0,
        position: 0,
        updated_at: String::new(),
        id: 0,
        revision: 0,
    });
    let Some((mut rows, revision, project_count)) = sidebar::page_rows(
        db,
        group,
        &needle,
        cursor.id,
        cursor.bucket,
        cursor.position,
        &cursor.updated_at,
        request.after.as_ref().map(|cursor| cursor.revision),
        principal.user_id(),
        i64::from(request.limit) + 1,
    )
    .await?
    else {
        return Ok(None);
    };
    let more = rows.len() > usize::from(request.limit);
    rows.truncate(usize::from(request.limit));
    let next = if more {
        rows.last().map(|r| ChatCursor {
            id: r.0,
            updated_at: r.2.clone(),
            bucket: r.4,
            position: r.5,
            revision,
        })
    } else {
        None
    };
    let page_len = rows.len();
    let rows = rows
        .into_iter()
        .map(|(id, title, updated_at, project_id, bucket, position)| {
            (
                id,
                title,
                updated_at,
                project_id,
                Some(ChatOrder { bucket, position }),
            )
        });
    let solo_threads = if request.group == ChatGroup::BotThreads {
        sidebar::solo_bot_threads(db, principal.user_id()).await?
    } else {
        Vec::new()
    };
    let rows: Vec<_> = rows
        .chain(
            solo_threads
                .into_iter()
                .map(|(id, title, updated_at, project_id)| {
                    (id, title, updated_at, project_id, None)
                }),
        )
        .collect();
    let ids: Vec<i64> = rows.iter().map(|row| row.0).collect();
    let mut bots = crate::storage::db::queries::bots::bot_ids_for(db, &ids).await?;
    let mut stops = sidebar::latest_stops(db, &ids).await?;
    let mut running = sidebar::going(db, &ids).await?;
    let mut started_by = crate::storage::db::queries::conversations::transcript::bot_starters(
        db,
        &ids,
        Some(principal.user_id()),
    )
    .await?;
    let mut positions = crate::storage::db::queries::conversations::chats::message_positions(
        db,
        Some(principal.user_id()),
        &ids,
    )
    .await?;
    let mut chats: Vec<_> = rows
        .into_iter()
        .map(|(id, title, updated_at, project_id, order)| {
            let stop = stops.remove(&id);
            let (seen_through, last_message_id, unread) = positions.remove(&id).unwrap_or_default();
            let going = running.remove(&id).unwrap_or_default();
            StoredChatSummary {
                started_by: started_by.remove(&id),
                unread,
                seen_through,
                last_message_id,
                id,
                title,
                updated_at,
                order,
                project_id,
                bot_ids: bots.remove(&id).unwrap_or_default(),
                limited: stop.is_some(),
                resets_at: stop.as_ref().and_then(|stop| {
                    let kanto_contracts::runs::RunStop::UsageLimit { resets_at, .. } = stop;
                    *resets_at
                }),
                stop,
                running_since: going.since,
                queued: going.queued,
            }
        })
        .collect();
    let solo_threads = chats.split_off(page_len);
    Ok(Some(ChatPage {
        chats,
        solo_threads,
        next,
        project_count,
        revision,
    }))
}

/// Literal substring matching: '%' and '_' in a title are not query operators.
fn needle(query: &str) -> String {
    format!(
        "%{}%",
        query
            .trim()
            .to_lowercase()
            .replace('!', "!!")
            .replace('%', "!%")
            .replace('_', "!_")
    )
}

fn group_key(group: &ChatGroup) -> i64 {
    match group {
        ChatGroup::All => -1,
        ChatGroup::BotThreads => -2,
        ChatGroup::Unassigned => 0,
        ChatGroup::Project(id) => *id,
    }
}

/// Total chats a search matches in a group, for the "N matches" line. Solo bot
/// threads are listed beside the group page and are not counted.
pub async fn match_count(
    db: &Database,
    principal: &Principal,
    request: &ChatMatchCount,
) -> Result<u64> {
    anyhow::ensure!(
        principal.is_admin() && request.valid(),
        "Chat browsing is not authorized"
    );
    sidebar::match_count(
        db,
        group_key(&request.group),
        &needle(&request.query),
        principal.user_id(),
    )
    .await
}

pub async fn place(caller: &AuthenticatedCaller, request: &ChatPlacement) -> Result<Option<i64>> {
    anyhow::ensure!(request.valid(), "Invalid chat placement");
    let mut tx = caller
        .resources()
        .store
        .database
        .write_transaction()
        .await?;
    caller.verify_in_transaction(&mut tx).await?;
    let revision = sidebar::revision(&mut tx).await?;
    if revision != request.revision {
        tx.rollback().await?;
        return Ok(None);
    }
    if !sidebar::place_between(&mut tx, request.chat_id, request.anchor_id, request.after).await? {
        tx.rollback().await?;
        return Ok(None);
    }
    let revision = sidebar::bump_version(&mut tx).await?;
    tx.commit().await?;
    Ok(Some(revision))
}
