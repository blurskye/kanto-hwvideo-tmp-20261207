//! Registered routes with disposable storage and authenticated principals; no providers.
use super::*;
use crate::{auth::http::HttpState, resources::RuntimeResources};
use dioxus::server::axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    response::Response,
    Router,
};
use kanto_runtime::storage::installed::DurableStore;
use serde_json::{json, Value};
use tower::ServiceExt;

struct Fixture {
    app: Router,
    owner: String,
    other: String,
    _root: crate::test_directory::TestDirectory,
}
impl Fixture {
    async fn new() -> Self {
        let root = crate::test_directory::TestDirectory::new("kanto-bot-ingress");
        let store = DurableStore::connect_at("sqlite::memory:", &root)
            .await
            .unwrap();
        store
            .identity()
            .create_initial_admin("owner", "owner", "fixture-hash", 0)
            .await
            .unwrap();
        sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('other','other','admin',true,1,1)")
            .execute(store.database.sqlite_pool().expect("SQLite fixture")).await.unwrap();
        let now = kanto_runtime::storage::unix_timestamp().unwrap() as i64;
        let owner = store
            .identity()
            .issue_session("owner", now)
            .await
            .unwrap()
            .token;
        let other = store
            .identity()
            .issue_session("other", now)
            .await
            .unwrap()
            .token;
        let resources = RuntimeResources::from_store(store, &root).unwrap();
        let security =
            HttpState::new(&resources.store, root.to_path_buf(), "http://localhost").unwrap();
        let app = crate::host::router(crate::host::headless_frontend(), resources, security);
        Self {
            app,
            owner,
            other,
            _root: root,
        }
    }
    async fn post(&self, token: &str, path: &str, body: Value) -> Response {
        let request = Request::builder()
            .method("POST")
            .uri(path)
            .header("host", "localhost")
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        self.app.clone().oneshot(request).await.unwrap()
    }
    async fn bots(&self, token: &str) -> Vec<Bot> {
        let response = self
            .post(token, "/api/bots/list", json!({"after":null}))
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        let page: BotPage =
            serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert!(page.next.is_none());
        page.bots
    }
    async fn update(&self, token: &str, request: &UpdateBotRequest) -> Response {
        self.post(token, "/api/bots/update", json!({"request":request}))
            .await
    }
}
#[tokio::test]
async fn namespaces_are_private_rename_keeps_the_id_and_delete_removes_values() {
    let f = Fixture::new().await;
    let save = "/api/settings/secrets/spaces/save";
    let created = f.post(&f.owner, save, json!({"name":"  Acme  "})).await;
    assert_eq!(created.status(), StatusCode::OK);
    let space: kanto_contracts::secrets::SecretSpace =
        serde_json::from_slice(&to_bytes(created.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(space.name, "Acme");
    for name in ["acME", "YOURS"] {
        assert_eq!(
            f.post(&f.owner, save, json!({"name":name})).await.status(),
            StatusCode::CONFLICT
        );
    }
    assert_eq!(
        f.post(&f.other, save, json!({"id":space.id,"name":"Other"}))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let renamed = f
        .post(&f.owner, save, json!({"id":space.id,"name":"Acme Ops"}))
        .await;
    assert_eq!(renamed.status(), StatusCode::OK);
    let renamed: Value =
        serde_json::from_slice(&to_bytes(renamed.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(renamed, json!({"id":space.id,"name":"Acme Ops"}));
    let secret = json!({
        "id":"fixture-secret", "definition":{
            "name":"OPS_TOKEN", "owner":{"kind":"space","id":space.id},
            "consumers":[{"kind":"tool_environment","id":"command_run","slot":"ENVIRONMENT"}],
        }, "replacement":"fictional-credential-value"
    });
    let response = f
        .post(
            &f.owner,
            "/api/settings/secrets/save",
            json!({"request":secret}),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let response = f
        .post(
            &f.owner,
            "/api/settings/secrets/spaces/secrets",
            json!({"id":space.id}),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), 4096).await.unwrap();
    let view: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        view["items"][0]["definition"]["owner"],
        secret["definition"]["owner"]
    );
    assert!(!String::from_utf8_lossy(&body).contains("fictional-credential-value"));
    assert_eq!(
        f.post(
            &f.owner,
            "/api/settings/secrets/spaces/delete",
            json!({"id":space.id})
        )
        .await
        .status(),
        StatusCode::OK
    );
    let load = f
        .post(
            &f.owner,
            "/api/settings/secrets/load",
            json!({"id":"fixture-secret"}),
        )
        .await;
    assert_eq!(load.status(), StatusCode::OK);
    assert_eq!(
        &to_bytes(load.into_body(), 1024).await.unwrap()[..],
        b"null"
    );
}

#[tokio::test]
async fn answering_a_missing_bot_ask_returns_the_retry_message() {
    let fixture = Fixture::new().await;
    let response = fixture
        .post(
            &fixture.owner,
            "/api/bots/asks/missing",
            json!({"allow": true}),
        )
        .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = to_bytes(response.into_body(), 1024).await.unwrap();
    assert_eq!(&body[..], b"Couldn't answer the request. Try again.");
}

async fn saved(response: Response) -> Bot {
    assert_eq!(response.status(), StatusCode::OK);
    serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap()).unwrap()
}

#[tokio::test]
async fn registered_bot_updates_conflict_for_stale_editors_and_hide_foreign_bots() {
    let f = Fixture::new().await;
    use kanto_contracts::bots::BotScope;
    let initial = NewBot {
        name: "Teammate".into(),
        instructions: "Original instructions".into(),
        agent_id: "agent".into(),
        tag: None,
        browser: false,
        ask_first: vec![
            BotScope::Commands,
            BotScope::Secret("KEY".into()),
            BotScope::AllProjects,
        ],
        ..Default::default()
    };
    let created = saved(
        f.post(&f.owner, "/api/bots/create", json!({"draft":initial}))
            .await,
    )
    .await;
    assert_eq!(created.revision, 1);
    assert_eq!(created.ask_first, [BotScope::Commands]);
    let opened = f.bots(&f.owner).await.remove(0);
    let stale = f.bots(&f.owner).await.remove(0);
    let mut newer = initial.clone();
    newer.instructions = "Newer saved instructions".into();
    newer.secrets.clear();
    newer.ask_first.push(BotScope::Messages);
    let request = UpdateBotRequest {
        id: opened.id.clone(),
        expected_revision: opened.revision,
        draft: newer,
    };
    let updated = saved(f.update(&f.owner, &request).await).await;
    assert_eq!(updated.revision, 2);
    assert_eq!(updated.instructions, "Newer saved instructions");
    assert_eq!(updated.ask_first, [BotScope::Commands, BotScope::Messages]);
    let mut stale_draft = initial.clone();
    stale_draft.name = "Stale rename".into();
    let stale_request = UpdateBotRequest {
        id: stale.id.clone(),
        expected_revision: stale.revision,
        draft: stale_draft,
    };
    assert_eq!(
        f.update(&f.owner, &stale_request).await.status(),
        StatusCode::CONFLICT
    );
    assert_eq!(f.bots(&f.owner).await, vec![updated.clone()]);

    // Even another administrator cannot edit this principal's bots.
    assert!(f.bots(&f.other).await.is_empty());
    let mut foreign = request.clone();
    foreign.expected_revision = updated.revision;
    assert_eq!(
        f.update(&f.other, &foreign).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        f.update(&f.other, &stale_request).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(f.bots(&f.owner).await, vec![updated.clone()]);
    assert_eq!(
        f.post(
            &f.owner,
            "/api/bots/update",
            json!({"request":{"id":created.id,"draft":initial}})
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(f.bots(&f.owner).await, vec![updated.clone()]);

    // Reloading exposes the saved revision; an intentional edit can then proceed.
    let reloaded = f.bots(&f.owner).await.remove(0);
    let mut next = request;
    next.expected_revision = reloaded.revision;
    next.draft.name = "Reviewed rename".into();
    let reviewed = saved(f.update(&f.owner, &next).await).await;
    assert_eq!(reviewed.revision, 3);
    assert_eq!(reviewed.instructions, updated.instructions);
    assert_eq!(reviewed.ask_first, updated.ask_first);
}

#[tokio::test]
async fn registered_bot_change_routes_list_nothing_and_refuse_unknown_bots() {
    let f = Fixture::new().await;
    let response = f.post(&f.owner, "/api/bots/changes/list", json!({})).await;
    assert_eq!(response.status(), StatusCode::OK);
    let listed: Vec<kanto_contracts::bots::BotChange> =
        serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    assert!(listed.is_empty());
    let target = json!({"target": {"bot_id": "bot_missing", "project_id": "none"}});
    for route in ["/api/bots/changes/discard", "/api/bots/changes/merge"] {
        let response = f.post(&f.owner, route, target.clone()).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{route}");
        let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        assert!(String::from_utf8_lossy(&body).contains("not available"));
    }
    let response = f
        .post(
            &f.owner,
            "/api/bots/changes/discard-reviewed",
            json!({"target": target["target"], "expected_revision": "reviewed"}),
        )
        .await;
    assert_ne!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    assert!(String::from_utf8_lossy(&body).contains("not available"));
    assert_eq!(
        f.post(&f.other, "/api/bots/changes/list", json!({}))
            .await
            .status(),
        StatusCode::OK
    );
}

async fn ids(response: Response) -> Vec<String> {
    assert_eq!(response.status(), StatusCode::OK);
    serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap()).unwrap()
}

#[tokio::test]
async fn registered_group_chat_routes_add_and_remove_bots_and_list_them_in_the_chat() {
    let f = Fixture::new().await;
    let draft = |name: &str| NewBot {
        name: name.into(),
        agent_id: "agent".into(),
        ..Default::default()
    };
    let ada = saved(
        f.post(&f.owner, "/api/bots/create", json!({"draft":draft("Ada")}))
            .await,
    )
    .await;
    let grace = saved(
        f.post(
            &f.owner,
            "/api/bots/create",
            json!({"draft":draft("Grace")}),
        )
        .await,
    )
    .await;
    let response = f
        .post(&f.owner, "/api/app/chat/create", json!({"title":"Team"}))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let chat: i64 =
        serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap()).unwrap();
    let add = |token: String, bot: String| {
        let f = &f;
        async move {
            f.post(
                &token,
                "/api/chats/bots/add",
                json!({"chat_id":chat,"bot_id":bot}),
            )
            .await
        }
    };
    assert_eq!(
        ids(add(f.owner.clone(), ada.id.clone()).await).await,
        [ada.id.clone()]
    );
    assert_eq!(
        ids(add(f.owner.clone(), grace.id.clone()).await).await,
        [ada.id.clone(), grace.id.clone()]
    );
    let listed = f
        .post(
            &f.owner,
            "/api/conversations/page",
            json!({"request":{"group":"All","query":"","after":null,"limit":100}}),
        )
        .await;
    assert_eq!(listed.status(), StatusCode::OK);
    let page: kanto_contracts::conversations::browse::ChatPage =
        serde_json::from_slice(&to_bytes(listed.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    assert_eq!(
        page.chats.iter().find(|c| c.id == chat).unwrap().bot_ids,
        [ada.id.clone(), grace.id.clone()]
    );
    // Another administrator can neither join nor change this chat, and says nothing of it.
    assert_eq!(
        add(f.other.clone(), grace.id.clone()).await.status(),
        StatusCode::BAD_REQUEST
    );
    let remove = |token: String, bot: String| {
        let f = &f;
        async move {
            f.post(
                &token,
                "/api/chats/bots/remove",
                json!({"chat_id":chat,"bot_id":bot}),
            )
            .await
        }
    };
    assert_eq!(
        remove(f.other.clone(), ada.id.clone()).await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        ids(remove(f.owner.clone(), ada.id.clone()).await).await,
        [grace.id.clone()]
    );
    assert!(ids(remove(f.owner.clone(), grace.id.clone()).await)
        .await
        .is_empty());
    assert_eq!(
        remove(f.owner.clone(), grace.id.clone()).await.status(),
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn creates_a_bot_with_a_client_id_no_agent_and_independent_memory() {
    let f = Fixture::new().await;
    let id = "bot_dee90a5a813d4de1b9dfc90fc5292855";
    let created = saved(
        f.post(
            &f.owner,
            "/api/bots/create",
            json!({"draft":{
                "id": id, "name":"Own prompts", "memory":{"file":false,"agent":true}
            }}),
        )
        .await,
    )
    .await;
    assert_eq!(created.id, id);
    assert!(created.agent_id.is_empty());
    assert_eq!(
        created.memory,
        kanto_contracts::memory::MemoryLayers::LEARNER
    );
    assert_eq!(f.bots(&f.owner).await[0], created);
}
