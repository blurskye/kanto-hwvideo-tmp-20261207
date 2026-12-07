//! Discord API/Gateway v10, JSON/uncompressed. Mention/DM text works without
//! privileged MESSAGE_CONTENT. Permission overwrites follow Discord's order.
use super::*;
use std::collections::{HashMap, VecDeque};
use std::time::Duration;

const MAX_PENDING_DISPATCHES: usize = 64;
const RESUME_GAP: &str =
    "Discord could not resume. Messages since the last saved position may be missing.";
const API: &str = "https://discord.com/api/v10";
fn get(http: &ConnectorTransport, credentials: &Credentials, path: &str) -> ConnectorRequest {
    http.get(format!("{API}{path}"))
        .header("Authorization", format!("Bot {}", credentials.bot))
}
async fn read(
    http: &ConnectorTransport,
    credentials: &Credentials,
    path: &str,
) -> anyhow::Result<Value> {
    Ok(metadata_request(get(http, credentials, path)).await?.0)
}
pub(crate) async fn check(
    http: &ConnectorTransport,
    credentials: &Credentials,
) -> anyhow::Result<Metadata> {
    let me = read(http, credentials, "/users/@me").await?;
    anyhow::ensure!(me["bot"] == true, "Discord credential is not a bot.");
    let user_id = id(&me, "id")?;
    Ok(Metadata { identity: user_id.clone(), user_id, app_id: None, username: me["username"].as_str().map(str::to_owned), scopes: vec![],
        explanation: "Discord bot identity verified. This adapter requests unprivileged guild/DM message intents; only direct/mentioned text is supported. Current channel/role grants are checked before send. No post.".into() })
}
fn bits(value: &Value) -> u64 {
    value
        .as_str()
        .and_then(|v| v.parse().ok())
        .or_else(|| value.as_u64())
        .unwrap_or(0)
}
pub(crate) fn permissions(
    guild: &str,
    bot: &str,
    roles: &[Value],
    member: &Value,
    channel: &Value,
) -> u64 {
    let member_roles: Vec<&str> = member["roles"]
        .as_array()
        .map(|rs| rs.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut permission = roles
        .iter()
        .filter(|role| {
            role["id"] == guild
                || role["id"]
                    .as_str()
                    .is_some_and(|id| member_roles.contains(&id))
        })
        .fold(0, |a, role| a | bits(&role["permissions"]));
    if permission & 8 != 0 {
        return u64::MAX;
    } // Platform admin, never Kanto admin.
    let overwrites = channel["permission_overwrites"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if let Some(everyone) = overwrites
        .iter()
        .find(|o| o["id"] == guild && o["type"] == 0)
    {
        permission = (permission & !bits(&everyone["deny"])) | bits(&everyone["allow"]);
    }
    let (mut deny, mut allow) = (0, 0);
    for o in &overwrites {
        if o["type"] == 0
            && o["id"]
                .as_str()
                .is_some_and(|id| member_roles.contains(&id))
        {
            deny |= bits(&o["deny"]);
            allow |= bits(&o["allow"]);
        }
    }
    permission = (permission & !deny) | allow;
    if let Some(own) = overwrites.iter().find(|o| o["type"] == 1 && o["id"] == bot) {
        permission = (permission & !bits(&own["deny"])) | bits(&own["allow"]);
    }
    permission
}
pub(crate) async fn permit(
    http: &ConnectorTransport,
    credentials: &Credentials,
    metadata: &Metadata,
    destination: &ExternalDestination,
) -> anyhow::Result<()> {
    let target = destination
        .thread_id
        .as_ref()
        .unwrap_or(&destination.conversation_id);
    let mut channel = read(http, credentials, &format!("/channels/{target}")).await?;
    anyhow::ensure!(
        channel["id"] == target.as_str(),
        "Discord channel identity mismatch."
    );
    if destination.direct {
        anyhow::ensure!(
            destination.source_id == metadata.user_id
                && destination.thread_id.is_none()
                && channel["type"] == 1,
            "Discord destination is not an authorized bot DM."
        );
        return Ok(());
    }
    anyhow::ensure!(
        channel["guild_id"] == destination.source_id,
        "Discord channel belongs to another guild."
    );
    if destination.thread_id.is_some() {
        anyhow::ensure!(
            channel["parent_id"] == destination.conversation_id
                && matches!(channel["type"].as_i64(), Some(10 | 11 | 12))
                && channel["thread_metadata"]["archived"] != true
                && channel["thread_metadata"]["locked"] != true,
            "Discord thread is unavailable, archived or belongs to another parent."
        );
        if channel["type"] == 12 {
            read(
                http,
                credentials,
                &format!("/channels/{target}/thread-members/@me"),
            )
            .await?;
        }
        channel = read(
            http,
            credentials,
            &format!("/channels/{}", destination.conversation_id),
        )
        .await?;
    }
    let roles = read(
        http,
        credentials,
        &format!("/guilds/{}/roles", destination.source_id),
    )
    .await?;
    let roles = roles
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Discord role metadata is invalid."))?;
    let member = read(
        http,
        credentials,
        &format!(
            "/guilds/{}/members/{}",
            destination.source_id, metadata.user_id
        ),
    )
    .await?;
    let timed_out = match &member["communication_disabled_until"] {
        Value::Null => false,
        Value::String(until) => {
            let until = chrono::DateTime::parse_from_rfc3339(until)
                .map_err(|_| anyhow::anyhow!("Discord membership timeout is invalid."))?;
            until.to_utc() > chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::now())
        }
        _ => anyhow::bail!("Discord membership timeout is invalid."),
    };
    anyhow::ensure!(
        member["pending"] != true && !timed_out,
        "Discord bot membership is pending or timed out."
    );
    let permission = permissions(
        &destination.source_id,
        &metadata.user_id,
        roles,
        &member,
        &channel,
    );
    let send = if destination.thread_id.is_some() {
        1u64 << 38
    } else {
        1u64 << 11
    };
    anyhow::ensure!(
        permission & (1 << 10) != 0 && permission & send != 0,
        "Discord bot lacks View Channel/Send Messages permission in this destination."
    );
    Ok(())
}
pub(crate) fn nonce(operation: DeliveryId<'_>) -> &str {
    let id = operation.as_str();
    &id[id.len() - 24..]
}

pub(crate) async fn send(
    http: &ConnectorTransport,
    credentials: &Credentials,
    destination: &ExternalDestination,
    text: &str,
    operation: DeliveryId<'_>,
) -> SendOutcome {
    let target = destination
        .thread_id
        .as_ref()
        .unwrap_or(&destination.conversation_id);
    // nonce uniqueness is only a few minutes; it does NOT justify crash retries.
    let nonce = nonce(operation);
    send_request(http.post(format!("{API}/channels/{target}/messages")).header("Authorization", format!("Bot {}", credentials.bot))
        .json(&json!({"content":text,"allowed_mentions":{"parse":[]},"nonce":nonce,"enforce_nonce":true})), ConnectorService::Discord).await
}
pub(crate) fn parse(
    value: &Value,
    metadata: &Metadata,
    thread_parent: Option<&str>,
) -> Option<VerifiedMessage> {
    if value["author"]["bot"] == true || value.get("webhook_id").is_some() {
        return None;
    }
    let channel = id(value, "channel_id").ok()?;
    let guild = match value.get("guild_id") {
        None | Some(Value::Null) => None,
        Some(_) => Some(id(value, "guild_id").ok()?),
    };
    let direct = guild.is_none();
    let destination = ExternalDestination {
        source_id: guild.unwrap_or_else(|| metadata.user_id.clone()),
        conversation_id: thread_parent.unwrap_or(&channel).to_owned(),
        thread_id: thread_parent.map(|_| channel.clone()),
        direct,
    };
    let mentioned = value["mentions"]
        .as_array()
        .is_some_and(|mentions| mentions.iter().any(|m| m["id"] == metadata.user_id))
        || value["referenced_message"]["author"]["id"] == metadata.user_id;
    Some(VerifiedMessage {
        event_id: id(value, "id").ok()?,
        sender_id: id(&value["author"], "id").ok()?,
        destination,
        text: value["content"].as_str()?.into(),
        mentioned,
    })
}
// The Gateway decides which messages the bot can see. Keep only the parent
// bindings verified by its thread events and named in this connector's grants.
fn update_threads<'a>(
    threads: &mut HashMap<&'a str, &'a ExternalDestination>,
    destinations: &'a [ExternalDestination],
    event: &str,
    data: &Value,
) {
    let guild = match event {
        "GUILD_CREATE" | "GUILD_DELETE" => data["id"].as_str(),
        "THREAD_CREATE" | "THREAD_UPDATE" | "THREAD_DELETE" | "THREAD_LIST_SYNC" => {
            data["guild_id"].as_str()
        }
        _ => return,
    };
    let Some(guild) = guild else {
        return;
    };
    let channels = match event {
        "GUILD_CREATE" | "THREAD_LIST_SYNC" => {
            let Some(channels) = data["threads"].as_array() else {
                return;
            };
            let parents = data["channel_ids"].as_array();
            threads.retain(|_, destination| {
                destination.source_id != guild
                    || parents.is_some_and(|ids| {
                        !ids.iter()
                            .any(|id| id.as_str() == Some(destination.conversation_id.as_str()))
                    })
            });
            channels.as_slice()
        }
        "GUILD_DELETE" => {
            threads.retain(|_, destination| destination.source_id != guild);
            return;
        }
        "THREAD_DELETE" => {
            if let Some(id) = data["id"]
                .as_str()
                .filter(|id| threads.get(*id).is_some_and(|d| d.source_id == guild))
            {
                threads.remove(id);
            }
            return;
        }
        _ => std::slice::from_ref(data),
    };
    for channel in channels {
        let Some(id) = channel["id"].as_str() else {
            continue;
        };
        if !matches!(channel["type"].as_i64(), Some(10 | 11 | 12))
            || channel
                .get("guild_id")
                .is_some_and(|id| id.as_str() != Some(guild))
        {
            continue;
        }
        if let Some((thread, destination)) = destinations.iter().find_map(|destination| {
            let thread = destination.thread_id.as_deref()?;
            (thread == id
                && !destination.direct
                && destination.source_id == guild
                && channel["parent_id"] == destination.conversation_id)
                .then_some((thread, destination))
        }) {
            threads.insert(thread, destination);
        }
    }
}

pub(crate) async fn listen(
    runtime: &ConnectorRuntime,
    http: &ConnectorTransport,
    record: &db::ConnectionRecord,
    binding: i64,
    listener: &super::super::network::CurrentConnector,
    credentials: &Credentials,
    metadata: &Metadata,
    mut stop: tokio::sync::watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let destinations = &record.definition.draft.access.destinations;
    let has_threads = destinations.iter().any(|d| d.thread_id.is_some());
    let gateway = read(http, credentials, "/gateway/bot").await?;
    anyhow::ensure!(
        gateway["shards"].as_i64() == Some(1),
        "Discord required sharding is unsupported by this connector."
    );
    let mut cursor: Value = serde_json::from_str(&record.cursor)?;
    let saved_threads = cursor
        .get("threads")
        .and_then(|saved| serde_json::from_value::<Vec<ExternalDestination>>(saved.clone()).ok());
    // Resume only replays missed dispatches, so it needs the thread map from
    // the committed sequence. Otherwise Identify gets a new guild snapshot.
    let resume = cursor["session_id"].as_str().is_some()
        && cursor["seq"].as_i64().is_some()
        && (!has_threads || saved_threads.is_some());
    let mut threads = HashMap::new();
    if let Some(saved_threads) = saved_threads.filter(|_| resume) {
        for destination in destinations {
            if let Some(thread) = destination.thread_id.as_deref() {
                if saved_threads.contains(destination) {
                    threads.insert(thread, destination);
                }
            }
        }
    }
    anyhow::ensure!(resume || gateway["session_start_limit"]["remaining"].as_i64().is_some_and(|s| s>0),"Discord Identify session-start capacity is exhausted; reconnect after the platform reset. Resume does not consume an Identify.");
    let base = if resume {
        cursor["resume_url"].as_str()
    } else {
        gateway["url"].as_str()
    }
    .ok_or_else(|| anyhow::anyhow!("Discord omitted Gateway URL."))?;
    let mut socket = socket(
        http,
        &format!("{}/?v=10&encoding=json", base.trim_end_matches('/')),
        false,
    )
    .await?;
    let hello = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        socket_next(http, &mut socket),
    )
    .await
    .map_err(|_| anyhow::anyhow!("Discord Hello timed out."))??
    .ok_or_else(|| anyhow::anyhow!("Discord Gateway closed before Hello."))?;
    http.socket_effect().await?;
    let hello = wire(hello)?.ok_or_else(|| anyhow::anyhow!("Discord omitted Hello."))?;
    let interval = hello["d"]["heartbeat_interval"]
        .as_u64()
        .filter(|v| (1000..=120000).contains(v))
        .ok_or_else(|| anyhow::anyhow!("Discord heartbeat interval is invalid."))?;
    anyhow::ensure!(hello["op"] == 10, "Discord did not send Gateway Hello.");
    if resume {
        socket_json(http, &mut socket, json!({"op":6,"d":{"token":credentials.bot,"session_id":cursor["session_id"],"seq":cursor["seq"]}})).await?;
    } else {
        socket_json(http, &mut socket, json!({"op":2,"d":{"token":credentials.bot,"intents":1|512|4096,"properties":{"os":"linux","browser":"Kanto","device":"Kanto"}}})).await?;
    }
    let jitter = rand::random::<u64>() % interval;
    let mut heartbeat = tokio::time::interval_at(
        tokio::time::Instant::now() + std::time::Duration::from_millis(jitter),
        std::time::Duration::from_millis(interval),
    );
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut ack = true;
    // Heartbeats use the latest received sequence; Resume uses the durable cursor.
    let mut last_received = cursor["seq"].as_i64();
    let mut pending: VecDeque<(Value, Option<VerifiedMessage>)> = VecDeque::new();
    let mut retry = tokio::time::interval(Duration::from_secs(1));
    retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            _ = stop.changed() => { let _ = socket.close(None).await; return Ok(()); },
            _ = heartbeat.tick() => {
                anyhow::ensure!(ack, "Discord heartbeat was not acknowledged; reconnect/resume required.");
                socket_json(http, &mut socket, json!({"op":1,"d":last_received})).await?; ack = false;
            },
            _ = retry.tick(), if !pending.is_empty() => {
                if let Some((saved_cursor, message)) = pending.front() {
                    match runtime.receive(listener, message.clone(), &saved_cursor.to_string()).await {
                        Ok(()) => {
                            let _ = pending.pop_front();
                            retry.reset_immediately();
                        }
                        Err(error) if error.is::<db::InboundQueueFull>() => retry.reset(),
                        Err(error) => return Err(error),
                    }
                }
            },
            frame = socket_next(http, &mut socket) => {
                let frame = frame?.ok_or_else(|| anyhow::anyhow!("Discord Gateway disconnected."))?;
                http.socket_effect().await?;
                if let Message::Close(Some(close)) = &frame {
                    // Invalid sequence and expired sessions require a fresh Identify.
                    if matches!(u16::from(close.code), 4007 | 4009)
                        && cursor["session_id"].is_string()
                    {
                        runtime.record_inbound_gap(record, binding, RESUME_GAP, true).await?;
                        anyhow::bail!(RESUME_GAP);
                    }
                }
                let Some(value) = wire(frame)? else { continue; };
                match value["op"].as_i64() {
                    Some(11) => ack = true,
                    Some(1) => { socket_json(http, &mut socket, json!({"op":1,"d":last_received})).await?; },
                    Some(7) => anyhow::bail!("Discord requested reconnect/resume."),
                    Some(9) => {
                        if value["d"] == false && cursor["session_id"].is_string() {
                            runtime.record_inbound_gap(record, binding, RESUME_GAP, true).await?;
                            anyhow::bail!(RESUME_GAP);
                        }
                        anyhow::bail!("Discord Gateway session is invalid; bounded reconnect required.");
                    },
                    Some(0) => {
                        if value["t"] == "READY" {
                            anyhow::ensure!(value["d"]["user"]["id"] == metadata.user_id, "Discord READY identity mismatch.");
                            cursor["session_id"] = json!(id(&value["d"], "session_id")?);
                            cursor["resume_url"] = json!(value["d"]["resume_gateway_url"].as_str().ok_or_else(|| anyhow::anyhow!("Discord omitted resume URL."))?);
                            db::listener_status(&runtime.database, &record.definition.id, record.definition.revision, binding, ConnectorStatus::Connected, "Discord Gateway READY; mention/DM text only, no unrelated history.").await?;
                        }
                        if value["t"] == "RESUMED" { db::listener_status(&runtime.database, &record.definition.id, record.definition.revision, binding, ConnectorStatus::Connected, "Discord Gateway resumed from committed cursor.").await?; }
                        let seq = value["s"].as_i64().ok_or_else(|| anyhow::anyhow!("Discord omitted dispatch sequence."))?;
                        last_received = Some(seq);
                        let event = value["t"].as_str().unwrap_or_default();
                        if has_threads {
                            update_threads(&mut threads, destinations, event, &value["d"]);
                            cursor["threads"] = json!(threads.values().collect::<Vec<_>>());
                        }
                        let message = if let ("MESSAGE_CREATE", Ok(channel)) = (event, id(&value["d"], "channel_id")) {
                            let parent = threads.get(channel.as_str())
                                .filter(|thread| value["d"]["guild_id"] == thread.source_id)
                                .map(|thread| thread.conversation_id.as_str());
                            if parent.is_none() && destinations.iter().any(|d| d.thread_id.as_deref() == Some(channel.as_str())) {
                                None
                            } else {
                            if value["d"]["author"]["id"] == metadata.user_id && value["d"]["author"]["bot"] == true {
                                if let (Some(nonce), Some(external), Some(text)) = (value["d"]["nonce"].as_str(),value["d"]["id"].as_str(),value["d"]["content"].as_str()) {
                                    let direct = value["d"]["guild_id"].is_null();
                                    let destination = ExternalDestination { source_id:value["d"]["guild_id"].as_str().unwrap_or(&metadata.user_id).into(),conversation_id:parent.unwrap_or(&channel).into(),thread_id:parent.map(|_|channel.clone()),direct };
                                    runtime.observe_delivery(record,binding,&destination,nonce,external,text).await?;
                                }
                            }
                                parse(&value["d"], metadata, parent)
                            }
                        } else { None };
                        cursor["seq"] = json!(seq);
                        if pending.is_empty() {
                            match runtime.receive(listener, message.clone(), &cursor.to_string()).await {
                                Ok(()) => continue,
                                Err(error) if error.is::<db::InboundQueueFull>() => retry.reset(),
                                Err(error) => return Err(error),
                            }
                        }
                        // Cursor-only dispatches can commit with the preceding message,
                        // but must never advance the cursor past an unaccepted one.
                        if message.is_none() {
                            if let Some((tail_cursor, _)) = pending.back_mut() {
                                *tail_cursor = cursor.clone();
                                continue;
                            }
                        }
                        anyhow::ensure!(
                            pending.len() < MAX_PENDING_DISPATCHES,
                            "Discord message buffer is full; reconnecting from the last saved cursor."
                        );
                        pending.push_back((cursor.clone(), message));
                    },
                    _ => {},
                }
            },
        }
    }
}
