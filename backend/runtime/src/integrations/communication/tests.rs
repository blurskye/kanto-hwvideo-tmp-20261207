//! Runtime permission/provenance and concrete wire fixtures. All custody roots and HTTP
//! peers are disposable and local to a test.
use super::*;
use adapters::{discord, slack, telegram, Metadata, SendOutcome};
use inbound::VerifiedMessage;
use serde_json::json;

fn telegram_metadata() -> Metadata {
    Metadata {
        identity: "1234".into(),
        user_id: "1234".into(),
        app_id: None,
        username: Some("fixture_bot".into()),
        scopes: vec![],
        explanation: String::new(),
    }
}
fn discord_metadata() -> Metadata {
    Metadata {
        identity: "999".into(),
        user_id: "999".into(),
        app_id: None,
        username: None,
        scopes: vec![],
        explanation: String::new(),
    }
}
fn slack_metadata() -> Metadata {
    Metadata {
        identity: "T1:U_BOT".into(),
        user_id: "U_BOT".into(),
        app_id: Some("A1".into()),
        username: None,
        scopes: vec!["app_mentions:read".into(), "channels:history".into()],
        explanation: String::new(),
    }
}
fn destination() -> ExternalDestination {
    ExternalDestination {
        source_id: "-100".into(),
        conversation_id: "-100".into(),
        thread_id: None,
        direct: false,
    }
}
fn message(event: &str, sender: &str) -> VerifiedMessage {
    VerifiedMessage {
        event_id: event.into(),
        sender_id: sender.into(),
        destination: destination(),
        text: "你好\r\n👩‍💻\n".into(),
        mentioned: true,
    }
}
struct Fixture {
    root: std::path::PathBuf,
    runtime: ConnectorRuntime,
    principal: Principal,
    view: ConnectorView,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

async fn record(f: &Fixture) -> db::ConnectionRecord {
    let mut tx = f.runtime.database.transaction().await.unwrap();
    let c = db::get(&mut tx, "owner", &f.view.definition.id)
        .await
        .unwrap()
        .unwrap();
    tx.commit().await.unwrap();
    c
}

#[test]
fn telegram_wire_preserves_unicode_utf16_mentions_and_rejects_bots_edits() {
    let update = json!({"update_id":5,"message":{"from":{"id":42,"is_bot":false},"chat":{"id":-100,"type":"group"},"text":"👩‍💻 @fixture_bot\r\n保持\n","entities":[{"type":"mention","offset":6,"length":12}]}});
    let parsed = telegram::parse(&update, &telegram_metadata())
        .unwrap()
        .message
        .unwrap();
    assert!(parsed.mentioned);
    assert_eq!(parsed.text, "👩‍💻 @fixture_bot\r\n保持\n");
    assert!(telegram::parse(
        &json!({"update_id":6,"edited_message":update["message"]}),
        &telegram_metadata()
    )
    .unwrap()
    .message
    .is_none());
    let mut bot = update;
    bot["message"]["from"]["is_bot"] = json!(true);
    assert!(telegram::parse(&bot, &telegram_metadata())
        .unwrap()
        .message
        .is_none());
}
#[test]
fn discord_gateway_message_fixture_rejects_webhooks_and_keeps_exact_thread_binding() {
    let value = json!({"id":"12","channel_id":"200","guild_id":"100","author":{"id":"42","bot":false},"content":"<@999> 保持\r\n","mentions":[{"id":"999"}]});
    let parsed = discord::parse(&value, &discord_metadata(), Some("150")).unwrap();
    assert!(parsed.mentioned);
    assert_eq!(parsed.destination.thread_id.as_deref(), Some("200"));
    assert_eq!(parsed.destination.conversation_id, "150");
    let mut webhook = value;
    webhook["webhook_id"] = json!("w");
    assert!(discord::parse(&webhook, &discord_metadata(), None).is_none());
}
#[test]
fn discord_role_overwrite_member_deny_beats_role_allow_without_kanto_expansion() {
    let roles = vec![
        json!({"id":"guild","permissions":"3072"}),
        json!({"id":"role","permissions":"0"}),
    ];
    let member = json!({"roles":["role"]});
    let channel = json!({"permission_overwrites":[{"id":"guild","type":0,"deny":"2048","allow":"0"},{"id":"role","type":0,"deny":"0","allow":"2048"},{"id":"bot","type":1,"deny":"2048","allow":"0"}]});
    let permission = discord::permissions("guild", "bot", &roles, &member, &channel);
    assert_eq!(permission & 2048, 0);
    assert_eq!(permission & 1024, 1024);
}
#[test]
fn slack_socket_event_fixture_dedupes_message_mention_and_rejects_foreign_app_workspace() {
    let mut value = json!({"type":"events_api","envelope_id":"env-1","payload":{"team_id":"T1","api_app_id":"A1","event_id":"Ev1","event":{"type":"app_mention","user":"U42","channel":"C1","ts":"123.0001","text":"<@U_BOT> 保持\r\n"}}});
    let mention = slack::parse(&value, &slack_metadata()).unwrap();
    value["payload"]["event"]["type"] = json!("message");
    value["payload"]["event"]["channel_type"] = json!("channel");
    value["payload"]["event_id"] = json!("Ev2");
    let message = slack::parse(&value, &slack_metadata()).unwrap();
    assert_eq!(message.event_id, mention.event_id);
    value["payload"]["api_app_id"] = json!("A_foreign");
    assert!(slack::parse(&value, &slack_metadata()).is_none());
    value["payload"]["api_app_id"] = json!("A1");
    value["payload"]["team_id"] = json!("T_foreign");
    assert!(slack::parse(&value, &slack_metadata()).is_none());
}
pub(super) async fn read_http_request(
    socket: &mut tokio::net::TcpStream,
) -> Option<(String, Vec<u8>)> {
    use tokio::io::AsyncReadExt;

    const LIMIT: usize = 64 * 1024;
    let mut bytes = Vec::new();
    let mut chunk = [0; 4096];
    let end = loop {
        let read = socket.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        bytes.extend_from_slice(&chunk[..read]);
        assert!(
            bytes.len() <= LIMIT,
            "fixture request headers exceed their bound"
        );
        if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
            break end + 4;
        }
    };
    let headers = std::str::from_utf8(&bytes[..end]).unwrap().to_owned();
    let length = headers
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map_or(0, |(_, value)| value.trim().parse::<usize>().unwrap());
    assert!(length <= LIMIT, "fixture request body exceeds its bound");
    let mut body = bytes.split_off(end);
    let received = body.len();
    assert!(
        received <= length,
        "unexpected trailing fixture request bytes"
    );
    body.resize(length, 0);
    socket.read_exact(&mut body[received..]).await.ok()?;
    Some((headers, body))
}

#[tokio::test]
async fn wire_rate_limit_is_retryable_and_a_later_success_is_confirmed() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let mut peer = tokio::task::JoinSet::new();
    peer.spawn(async move {
        for (status, headers, body) in [
            ("429 Too Many Requests", "Retry-After: 1\r\n", "{}"),
            ("200 OK", "", r#"{"ok":true,"result":{"message_id":7}}"#),
        ] {
            let (mut socket, _) = listener.accept().await.unwrap();
            let (_, request_body) = read_http_request(&mut socket).await.unwrap();
            assert_eq!(request_body, b"same-message");
            let response = format!(
                "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len(),
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        }
    });
    let http = network::tests::disposable_transport(
        reqwest::Client::builder().no_proxy().build().unwrap(),
        crate::resources::RuntimeLifecycle::new_shared(),
    )
    .await;
    let send = || {
        adapters::send_request(
            http.post(format!("http://{address}/fixture"))
                .body("same-message"),
            ConnectorService::Telegram,
        )
    };
    assert!(matches!(send().await, SendOutcome::RateLimited(1)));
    assert!(matches!(send().await, SendOutcome::Sent(id) if id == "7"));
    peer.join_next().await.unwrap().unwrap();
}

#[tokio::test]
async fn wire_malformed_success_is_unknown() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let mut peer = tokio::task::JoinSet::new();
    peer.spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let (_, request_body) = read_http_request(&mut socket).await.unwrap();
        assert_eq!(request_body, b"fixture-only");
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nConnection: close\r\n\r\n{")
            .await
            .unwrap();
    });
    let lifecycle = crate::resources::RuntimeLifecycle::new_shared();
    let http = network::tests::disposable_transport(
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap(),
        lifecycle,
    )
    .await;
    let result = adapters::send_request(
        http.post(format!("http://{address}/fixture"))
            .body("fixture-only"),
        ConnectorService::Telegram,
    )
    .await;
    assert!(matches!(result, SendOutcome::Unknown));
    peer.join_next().await.unwrap().unwrap();
}
#[test]
fn access_requires_exact_destination_and_disallows_unsupported_features() {
    let mut draft = ConnectorDraft {
        service: ConnectorService::Discord,
        label: "test".into(),
        bot_id: "bot".into(),
        access: Default::default(),
    };
    draft.access.actions.push(ConnectorAction::Attachments);
    assert!(validate_draft(&draft).is_err());
    draft.access.actions.clear();
    draft.access.response_mode = ResponseMode::AllPermitted;
    assert!(validate_draft(&draft).is_err());

    draft.access.response_mode = ResponseMode::MentionOrDirect;
    draft.access.actions.push(ConnectorAction::SendText);
    let pinned = ExternalDestination {
        source_id: "42".into(),
        conversation_id: "99".into(),
        thread_id: None,
        direct: true,
    };
    draft.access.destinations.push(pinned.clone());
    assert!(validate_draft(&draft).is_ok());
    assert!(permits(&draft.access, &pinned, ConnectorAction::SendText));
    let lookalike = ExternalDestination {
        direct: false,
        ..pinned
    };
    assert!(!permits(
        &draft.access,
        &lookalike,
        ConnectorAction::SendText
    ));
}

#[tokio::test]
async fn connector_create_and_rotate_commit_credentials_in_the_same_database() {
    use crate::storage::db::test_support::{execute, Fixture};

    let fixture = Fixture::sqlite().await;
    execute(
        &fixture.database,
        "insert into users(id,username,role,created_at,updated_at) values('owner','owner','admin',1,1) on conflict(id) do nothing",
    )
    .await
    .unwrap();
    execute(
        &fixture.database,
        "insert into bots(id,principal_id,name,icon,agent_id,created_at) values('bot','owner','Bot','bot','coding',1)",
    )
    .await
    .unwrap();
    let owner =
        crate::storage::db::test_support::owner_caller(&fixture.database, &fixture.root).await;
    let resources = owner.resources();
    let custody = resources.credentials.clone();
    let runtime = ConnectorRuntime::new(
        fixture.database.clone(),
        custody,
        resources.handles.lifecycle.clone(),
        Arc::new(CapturedConnectorHttp(reqwest::Client::new(), None)),
        Arc::new(UnavailableAdmission),
    );
    let mut id = None;
    let mut revision = None;
    let mut previous = None;
    for (operation, token) in [("create", "1234:fixture"), ("rotate", "1234:replacement")] {
        let saved = runtime
            .save(
                &owner,
                SaveConnector {
                    operation_id: operation.into(),
                    id,
                    expected_revision: revision,
                    draft: ConnectorDraft {
                        service: ConnectorService::Telegram,
                        label: "Telegram".into(),
                        bot_id: "bot".into(),
                        access: ConnectorAccess {
                            destinations: vec![],
                            sender_ids: vec![],
                            actions: vec![],
                            response_mode: ResponseMode::MentionOrDirect,
                        },
                    },
                    replacement: Some(ConnectorCredentialWrite {
                        bot_token: token.into(),
                        app_token: None,
                    }),
                },
            )
            .await
            .unwrap();
        let mut tx = fixture.database.transaction().await.unwrap();
        let stored = db::get(&mut tx, "owner", &saved.definition.id)
            .await
            .unwrap()
            .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(runtime.resolve(&stored).await.unwrap().bot, token);
        if let Some(key) = previous.as_deref() {
            assert_eq!(
                values::credential(&fixture.database, key).await.unwrap(),
                None
            );
        }
        previous = Some(stored.credentials.bot);
        id = Some(saved.definition.id);
        revision = Some(saved.definition.revision);
    }
}

pub struct UnavailableAdmission;
impl ConnectorAdmission for UnavailableAdmission {
    fn support(&self) -> Result<(), &'static str> {
        Err("External sender-scoped normal work admission is not installed. Existing admission requires administrator authority; connector input must not inherit it.")
    }
    fn admit<'a>(&'a self, _: &'a str) -> AdmissionFuture<'a, AdmissionOutcome> {
        Box::pin(async { anyhow::bail!("External sender-scoped admission is unavailable.") })
    }
    fn reconcile<'a>(&'a self, _: &'a str) -> AdmissionFuture<'a, Option<AdmissionOutcome>> {
        Box::pin(async { Ok(None) })
    }
}
