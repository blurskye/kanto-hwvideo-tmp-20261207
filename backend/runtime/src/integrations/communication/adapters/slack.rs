//! Slack Web API + Socket Mode. Bot and app credentials stay separate; envelope
//! ACK follows durable event dedupe. No conversations.history/replies reads.
use super::*;
use std::collections::VecDeque;
use std::time::Duration;

const MAX_PENDING_ENVELOPES: usize = 32;
const IDLE_TIMEOUT: Duration = Duration::from_secs(90);

fn request(http: &ConnectorTransport, token: &str, method: &'static str) -> ConnectorRequest {
    http.post(format!("https://slack.com/api/{method}"))
        .bearer_auth(token)
}
async fn call(
    http: &ConnectorTransport,
    token: &str,
    method: &'static str,
    body: Value,
) -> anyhow::Result<(Value, Vec<String>)> {
    let (value, scopes) = metadata_request(request(http, token, method).json(&body)).await?;
    anyhow::ensure!(
        value["ok"] == true,
        "Slack rejected metadata operation; verify scopes and membership."
    );
    Ok((value, scopes))
}
pub(crate) async fn check(
    http: &ConnectorTransport,
    credentials: &Credentials,
) -> anyhow::Result<Metadata> {
    let (auth, scopes) = call(http, &credentials.bot, "auth.test", json!({})).await?;
    let team = id(&auth, "team_id")?;
    let user_id = id(&auth, "user_id")?;
    let bot = id(&auth, "bot_id")?;
    let (bot, _) = call(http, &credentials.bot, "bots.info", json!({"bot":bot})).await?;
    let app_id = id(&bot["bot"], "app_id")?;
    let app = credentials
        .app
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("Slack Socket Mode requires the saved app token."))?;
    // Validates connections:write but does not mount a listener or post a message.
    let (opened, _) = call(http, app, "apps.connections.open", json!({})).await?;
    anyhow::ensure!(
        opened["url"].as_str().is_some(),
        "Slack omitted Socket Mode connection URL."
    );
    Ok(Metadata { identity: format!("{team}:{user_id}"), user_id, app_id: Some(app_id), username: None, scopes,
        explanation: "Slack bot identity and app-token connection permission checked. App/bot pairing is verified by Socket Mode Hello on connection; connected status is not inferred from this check. No post or history fetch.".into() })
}
pub(crate) async fn permit(
    http: &ConnectorTransport,
    credentials: &Credentials,
    metadata: &Metadata,
    destination: &ExternalDestination,
) -> anyhow::Result<()> {
    let team = metadata.identity.split_once(':').map(|p| p.0).unwrap_or("");
    anyhow::ensure!(
        team == destination.source_id && metadata.scopes.iter().any(|s| s == "chat:write"),
        "Slack workspace/chat:write grant is unavailable."
    );
    let (value, _) = call(http, &credentials.bot, "conversations.info", json!({"channel":destination.conversation_id,"include_locale":false,"include_num_members":false})).await?;
    let channel = &value["channel"];
    anyhow::ensure!(
        channel["id"] == destination.conversation_id
            && channel["is_archived"] != true
            && channel["is_frozen"] != true,
        "Slack destination is unavailable, archived or frozen."
    );
    anyhow::ensure!(
        (channel["is_im"] == true) == destination.direct,
        "Slack destination kind changed."
    );
    anyhow::ensure!(
        channel["is_mpim"] != true,
        "Slack group DMs are not supported by this adapter."
    );
    let mut member = if destination.direct {
        channel["user"].as_str().is_some() && channel["is_open"] != false
    } else {
        channel["is_member"] == true
    };
    if !member && !destination.direct {
        let mut cursor = String::new();
        for _ in 0..8 {
            let (page, _) = call(
                http,
                &credentials.bot,
                "conversations.members",
                json!({"channel":destination.conversation_id,"limit":200,"cursor":cursor}),
            )
            .await?;
            let members = page["members"]
                .as_array()
                .ok_or_else(|| anyhow::anyhow!("Slack membership page is invalid."))?;
            anyhow::ensure!(
                members.len() <= 200,
                "Slack membership page exceeds its limit."
            );
            if members
                .iter()
                .any(|user| user.as_str() == Some(metadata.user_id.as_str()))
            {
                member = true;
                break;
            }
            cursor = page["response_metadata"]["next_cursor"]
                .as_str()
                .unwrap_or("")
                .to_owned();
            anyhow::ensure!(
                cursor.len() <= 512,
                "Slack membership cursor exceeds its limit."
            );
            if cursor.is_empty() {
                break;
            }
        }
    }
    anyhow::ensure!(
        member,
        "Slack bot membership could not be verified within the bounded metadata scan."
    );
    let restriction = if destination.thread_id.is_some() {
        &channel["properties"]["threads_restricted_to"]
    } else {
        &channel["properties"]["posting_restricted_to"]
    };
    anyhow::ensure!(channel["is_read_only"] != true && restriction.is_null(), "Slack destination has posting restrictions this adapter cannot safely expand; send is denied.");
    Ok(())
}
pub(crate) fn client_message_id(operation: DeliveryId<'_>) -> String {
    uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_URL, operation.as_str().as_bytes()).to_string()
}

pub(crate) async fn send(
    http: &ConnectorTransport,
    credentials: &Credentials,
    destination: &ExternalDestination,
    text: &str,
    operation: DeliveryId<'_>,
) -> SendOutcome {
    let stable = client_message_id(operation);
    let mut body = json!({"channel":destination.conversation_id,"text":text,"mrkdwn":false,"parse":"none","unfurl_links":false,"unfurl_media":false,"client_msg_id":stable});
    if let Some(thread) = &destination.thread_id {
        body["thread_ts"] = json!(thread);
        body["reply_broadcast"] = json!(false);
    }
    // client_msg_id isn't a durable exactly-once promise. Lost ACK stays unknown.
    send_request(
        request(http, &credentials.bot, "chat.postMessage").json(&body),
        ConnectorService::Slack,
    )
    .await
}
pub(crate) fn parse(envelope: &Value, metadata: &Metadata) -> Option<VerifiedMessage> {
    if envelope["type"] != "events_api" {
        return None;
    }
    let payload = &envelope["payload"];
    let team = metadata.identity.split_once(':')?.0;
    if payload["team_id"] != team || payload["api_app_id"].as_str() != metadata.app_id.as_deref() {
        return None;
    }
    let event = &payload["event"];
    if event["type"] != "message" && event["type"] != "app_mention" {
        return None;
    }
    if event.get("subtype").is_some() || event.get("bot_id").is_some() {
        return None;
    }
    let user = id(event, "user").ok()?;
    if user == metadata.user_id {
        return None;
    }
    let direct = event["channel_type"] == "im";
    let supported_scope = if event["type"] == "app_mention" {
        "app_mentions:read"
    } else if direct {
        "im:history"
    } else if event["channel_type"] == "group" {
        "groups:history"
    } else {
        "channels:history"
    };
    if !metadata.scopes.iter().any(|scope| scope == supported_scope) {
        return None;
    }
    let channel = id(event, "channel").ok()?;
    let timestamp = id(event, "ts").ok()?;
    let thread_id = match event.get("thread_ts") {
        None | Some(Value::Null) => None,
        Some(_) => Some(id(event, "thread_ts").ok()?),
    };
    let text = event["text"].as_str()?.to_owned();
    let mentioned =
        event["type"] == "app_mention" || text.contains(&format!("<@{}>", metadata.user_id));
    Some(VerifiedMessage {
        event_id: format!("{team}.{channel}.{timestamp}"),
        sender_id: user,
        destination: ExternalDestination {
            source_id: team.into(),
            conversation_id: channel,
            thread_id,
            direct,
        },
        text,
        mentioned,
    })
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
    let app = credentials
        .app
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("Slack app credential is unavailable."))?;
    let (open, _) = call(http, app, "apps.connections.open", json!({})).await?;
    let url = open["url"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("Slack Socket Mode URL missing."))?;
    let mut socket = socket(http, url, true).await?;
    let mut verified = false;
    let mut pending: VecDeque<(String, VerifiedMessage)> = VecDeque::new();
    let mut reported_overflow = false;
    let mut idle_deadline = tokio::time::Instant::now() + IDLE_TIMEOUT;
    let mut retry = tokio::time::interval(Duration::from_secs(1));
    retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            _ = stop.changed() => { let _ = socket.close(None).await; return Ok(()); },
            _ = tokio::time::sleep_until(idle_deadline) => {
                anyhow::bail!("Slack Socket Mode was idle without heartbeat; reconnect required.");
            },
            _ = retry.tick(), if !pending.is_empty() => {
                if let Some((envelope, message)) = pending.front() {
                    match runtime.receive(listener, Some(message.clone()), "{}").await {
                        Ok(()) => {
                            socket_json(http, &mut socket, json!({"envelope_id":envelope})).await?;
                            let _ = pending.pop_front();
                            if pending.is_empty() {
                                reported_overflow = false;
                            } else {
                                retry.reset_immediately();
                            }
                        }
                        Err(error) if error.is::<db::InboundQueueFull>() => retry.reset(),
                        Err(error) => return Err(error),
                    }
                }
            },
            frame = socket_next(http, &mut socket) => {
                let frame = frame?.ok_or_else(|| anyhow::anyhow!("Slack Socket Mode disconnected."))?;
                idle_deadline = tokio::time::Instant::now() + IDLE_TIMEOUT;
                http.socket_effect().await?;
                let Some(value) = wire(frame)? else { http.socket_effect().await?; socket.flush().await.map_err(|_| anyhow::anyhow!("Slack heartbeat response failed."))?; continue; };
                if value["type"] == "hello" {
                    anyhow::ensure!(value["connection_info"]["app_id"].as_str() == metadata.app_id.as_deref(), "Slack app credential belongs to another app; no inbound events accepted.");
                    verified = true;
                    db::listener_status(&runtime.database, &record.definition.id, record.definition.revision, binding, ConnectorStatus::Connected, "Slack Socket Mode Hello verified; scoped text events only, no history fetch.").await?;
                    continue;
                }
                if value["type"] == "disconnect" { anyhow::bail!("Slack requested fresh Socket Mode URL."); }
                anyhow::ensure!(verified, "Slack delivered an event before verified Hello.");
                if let Some(envelope) = value["envelope_id"].as_str() {
                    anyhow::ensure!(envelope.len() <= 128, "Slack envelope identity exceeds its limit.");
                    let payload = &value["payload"]; let event = &payload["event"];
                    if value["type"] == "events_api" && payload["team_id"].as_str() == metadata.identity.split_once(':').map(|p|p.0)
                        && payload["api_app_id"].as_str() == metadata.app_id.as_deref() && event["user"] == metadata.user_id {
                        if let (Some(wire_id),Some(external),Some(text),Some(channel)) = (event["client_msg_id"].as_str(),event["ts"].as_str(),event["text"].as_str(),event["channel"].as_str()) {
                            let destination = ExternalDestination { source_id:payload["team_id"].as_str().unwrap_or("").into(),conversation_id:channel.into(),thread_id:event["thread_ts"].as_str().map(str::to_owned),direct:event["channel_type"] == "im" };
                            runtime.observe_delivery(record,binding,&destination,wire_id,external,text).await?;
                        }
                    }
                    let message = parse(&value, metadata);
                    if pending.is_empty() || message.is_none() {
                        match runtime.receive(listener, message.clone(), "{}").await {
                            Ok(()) => {
                                socket_json(http, &mut socket, json!({"envelope_id":envelope})).await?;
                                continue;
                            }
                            Err(error) if error.is::<db::InboundQueueFull>() => retry.reset(),
                            Err(error) => return Err(error),
                        }
                    }
                    if let Some(message) = message {
                        if pending.iter().any(|(id, _)| id == envelope) {
                            continue;
                        }
                        if pending.len() < MAX_PENDING_ENVELOPES {
                            pending.push_back((envelope.to_owned(), message));
                        } else if !reported_overflow {
                            // Keep the queued envelopes and do not acknowledge overflow.
                            runtime.record_inbound_gap(record, binding,
                                "Slack sent more messages than could be buffered. Unacknowledged messages may be missing.",
                                false,
                            ).await?;
                            reported_overflow = true;
                        }
                    }
                }
            },
        }
    }
}
