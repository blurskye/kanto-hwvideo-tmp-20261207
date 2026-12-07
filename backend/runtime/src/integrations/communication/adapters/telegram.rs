//! Telegram Bot API: getMe/getWebhookInfo checks, getUpdates cursor ownership,
//! getChatMember upper-bound permissions and sendMessage. Never delete webhooks.
use super::*;
fn request(
    http: &ConnectorTransport,
    credentials: &Credentials,
    method: &'static str,
) -> ConnectorRequest {
    // Bot API token is required in the URL. Requests/errors are never Debug/logged.
    http.post(format!(
        "https://api.telegram.org/bot{}/{method}",
        credentials.bot
    ))
}
async fn call(
    http: &ConnectorTransport,
    credentials: &Credentials,
    method: &'static str,
    body: Value,
) -> anyhow::Result<Value> {
    let (value, _) = metadata_request(request(http, credentials, method).json(&body)).await?;
    anyhow::ensure!(
        value["ok"] == true,
        "Telegram rejected the metadata operation."
    );
    Ok(value["result"].clone())
}
pub(crate) async fn check(
    http: &ConnectorTransport,
    credentials: &Credentials,
) -> anyhow::Result<Metadata> {
    let me = call(http, credentials, "getMe", json!({})).await?;
    anyhow::ensure!(
        me["is_bot"] == true,
        "Telegram credential is not a bot identity."
    );
    let bot = me["id"]
        .as_i64()
        .filter(|v| *v > 0)
        .ok_or_else(|| anyhow::anyhow!("Telegram omitted bot identity."))?
        .to_string();
    let webhook = call(http, credentials, "getWebhookInfo", json!({})).await?;
    anyhow::ensure!(webhook["url"].as_str() == Some(""), "This Telegram bot has a webhook owned elsewhere. Explicitly remove it in Telegram before using Kanto polling; Kanto will not remove it automatically.");
    let username = me["username"].as_str().map(str::to_owned);
    let scopes = if me["can_read_all_group_messages"] == true {
        vec!["can_read_all_group_messages".into()]
    } else {
        vec![]
    };
    Ok(Metadata { identity: bot.clone(), user_id: bot, app_id: None, username, scopes,
        explanation: "Bot identity verified; no webhook conflict. Group privacy and current membership remain platform upper bounds. No message posted.".into() })
}
pub(crate) async fn permit(
    http: &ConnectorTransport,
    credentials: &Credentials,
    metadata: &Metadata,
    destination: &ExternalDestination,
) -> anyhow::Result<()> {
    let chat = call(
        http,
        credentials,
        "getChat",
        json!({"chat_id":destination.conversation_id}),
    )
    .await?;
    anyhow::ensure!(
        chat["id"].as_i64().map(|v| v.to_string()).as_deref()
            == Some(destination.conversation_id.as_str()),
        "Telegram chat identity mismatch."
    );
    let direct = chat["type"] == "private";
    anyhow::ensure!(
        direct == destination.direct,
        "Telegram destination kind changed."
    );
    if direct {
        anyhow::ensure!(
            destination.thread_id.is_none(),
            "Private Telegram topics are not supported by this text adapter."
        );
        return Ok(());
    }
    let member = call(
        http,
        credentials,
        "getChatMember",
        json!({"chat_id":destination.conversation_id,"user_id":metadata.user_id}),
    )
    .await?;
    let status = member["status"].as_str().unwrap_or("");
    let permitted = match status {
        "creator" => true,
        "administrator" if chat["type"] == "channel" => member["can_post_messages"] == true,
        "administrator" => true,
        "member" => chat["permissions"]["can_send_messages"] == true,
        "restricted" => member["is_member"] == true && member["can_send_messages"] == true,
        _ => false,
    };
    anyhow::ensure!(
        permitted,
        "Telegram membership does not permit sending in this chat."
    );
    if destination.thread_id.is_some() {
        anyhow::ensure!(
            chat["is_forum"] == true,
            "Telegram topic send requires a forum chat."
        );
    }
    Ok(())
}
pub(crate) async fn send(
    http: &ConnectorTransport,
    credentials: &Credentials,
    destination: &ExternalDestination,
    text: &str,
) -> SendOutcome {
    let mut body = json!({"chat_id":destination.conversation_id,"text":text,"link_preview_options":{"is_disabled":true}});
    if let Some(thread) = &destination.thread_id {
        if let Ok(thread) = thread.parse::<i64>() {
            body["message_thread_id"] = json!(thread);
        } else {
            return SendOutcome::Rejected;
        }
    }
    send_request(
        request(http, credentials, "sendMessage").json(&body),
        ConnectorService::Telegram,
    )
    .await
}
pub(crate) struct Update {
    id: i64,
    pub(crate) message: Option<VerifiedMessage>,
}

pub(crate) fn parse(update: &Value, metadata: &Metadata) -> Option<Update> {
    let id = update["update_id"]
        .as_i64()
        .filter(|id| *id >= 0 && *id < i64::MAX)?;
    Some(Update {
        id,
        message: parse_message(update, id, metadata),
    })
}

fn parse_message(update: &Value, id: i64, metadata: &Metadata) -> Option<VerifiedMessage> {
    let message = update.get("message")?; // edited/channel posts are not fresh work.
    let from = message.get("from")?;
    if from["is_bot"] == true {
        return None;
    }
    let sender = from["id"].as_i64()?.to_string();
    let chat = message["chat"]["id"].as_i64()?.to_string();
    let text = message["text"].as_str()?.to_owned();
    let mentioned = message["reply_to_message"]["from"]["id"]
        .as_i64()
        .map(|v| v.to_string())
        .as_ref()
        == Some(&metadata.user_id)
        || message["entities"].as_array().is_some_and(|entities| {
            entities.iter().any(|entity| {
                let Some(offset) = entity["offset"].as_u64() else {
                    return false;
                };
                let Some(length) = entity["length"].as_u64() else {
                    return false;
                };
                let utf16: Vec<_> = text.encode_utf16().collect();
                let Some(slice) =
                    utf16.get(offset as usize..offset.saturating_add(length) as usize)
                else {
                    return false;
                };
                let Ok(fragment) = String::from_utf16(slice) else {
                    return false;
                };
                let Some(username) = &metadata.username else {
                    return false;
                };
                (entity["type"] == "mention"
                    && fragment.eq_ignore_ascii_case(&format!("@{username}")))
                    || (entity["type"] == "bot_command"
                        && fragment
                            .rsplit_once('@')
                            .is_some_and(|(_, suffix)| suffix.eq_ignore_ascii_case(username)))
            })
        });
    let thread_id = match message.get("message_thread_id") {
        Some(value) => Some(value.as_i64()?.to_string()),
        None => None,
    };
    Some(VerifiedMessage {
        event_id: id.to_string(),
        sender_id: sender,
        destination: ExternalDestination {
            source_id: chat.clone(),
            conversation_id: chat,
            thread_id,
            direct: message["chat"]["type"] == "private",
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
    let cursor: Value = serde_json::from_str(&record.cursor)?;
    let mut offset = cursor["offset"].as_i64().unwrap_or(0);
    let mut verified = false;
    loop {
        let response = tokio::select! {
            biased;
            _ = stop.changed() => return Ok(()),
            response = request(http, credentials, "getUpdates").timeout(std::time::Duration::from_secs(35)).json(&json!({"offset":offset,"limit":50,"timeout":25,"allowed_updates":["message"]})).send() => response.map_err(|_| anyhow::anyhow!("Telegram polling failed."))?,
        };
        if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(CheckError::RetryAfter(rate_limited_response(response).await).into());
        }
        anyhow::ensure!(
            response.status().is_success(),
            "Telegram polling rejected; another listener/webhook or credentials may conflict."
        );
        let retry_after = retry_after_header(&response);
        let value = json_response(response).await?;
        if rate_limited_envelope(&value) {
            return Err(CheckError::RetryAfter(retry_delay(retry_after, &value)).into());
        }
        anyhow::ensure!(value["ok"] == true, "Telegram polling was rejected.");
        if !verified {
            db::listener_status(
                &runtime.database,
                &record.definition.id,
                record.definition.revision,
                binding,
                ConnectorStatus::Connected,
                "Telegram authenticated polling accepted; no channel history is fetched.",
            )
            .await?;
            verified = true;
        }
        let updates = value["result"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("Telegram update batch is invalid."))?;
        anyhow::ensure!(
            updates.len() <= 50,
            "Telegram update batch exceeds its limit."
        );
        let mut parsed: Vec<_> = updates
            .iter()
            .filter_map(|update| parse(update, metadata))
            .filter(|update| update.id >= offset)
            .collect();
        anyhow::ensure!(
            updates.is_empty() || !parsed.is_empty(),
            "Telegram update batch has no IDs at or after the current offset."
        );
        parsed.sort_by_key(|update| update.id);
        for update in parsed {
            if update.id < offset {
                continue;
            }
            let next = update.id + 1;
            runtime
                .receive(
                    listener,
                    update.message,
                    &json!({"offset":next}).to_string(),
                )
                .await?;
            offset = next; // acknowledged by the NEXT getUpdates, after commit.
        }
    }
}
