//! The Skills panel through the authenticated, registered HTTP API.
use super::*;
use kanto_contracts::skills::*;
use serde_json::{json, Value};

async fn post(app: &Router, token: Option<&str>, path: &str, body: Value) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(request(path, "POST", token, &body.to_string()))
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 256 * 1024).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn listed(app: &Router, token: &str, name: &str) -> Option<SkillListingEntry> {
    let (status, value) = post(
        app,
        Some(token),
        "/api/settings/skills/list",
        json!({"request": SkillListingScope::Personal.first_page()}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");
    serde_json::from_value::<SkillListingPage>(value)
        .unwrap()
        .entries
        .into_iter()
        .find(|entry| entry.target.name == name)
}

#[test]
fn skills_preview_install_switch_and_remove_over_http() {
    crate::test_directory::run_in_child(
        "KANTO_SKILLS_INSTALL_FIXTURE",
        "host::tests::skills::skills_preview_install_switch_and_remove_over_http",
        &[],
        |_| {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(check_preview_install_switch_and_remove())
        },
    );
}

async fn check_preview_install_switch_and_remove() {
    let (_root, store, app) = app().await;
    let now = kanto_runtime::storage::unix_timestamp().unwrap() as i64;
    let session = store.identity().issue_session("owner", now).await.unwrap();
    let token = session.token.as_str();
    let name = format!("http-skill-{:08x}", rand::random::<u32>());
    let pack = crate::test_directory::TestDirectory::new("kanto-pack");
    std::fs::create_dir_all(pack.join(&name)).unwrap();
    std::fs::write(
        pack.join(&name).join("SKILL.md"),
        format!("---\nname: {name}\ndescription: Installed in a test.\n---\nSteps.\n"),
    )
    .unwrap();
    let source = pack.display().to_string();

    let (status, value) = post(
        &app,
        None,
        "/api/settings/skills/list",
        json!({"request": SkillListingScope::Personal.first_page()}),
    )
    .await;
    assert!(!status.is_success(), "{value}");

    let (status, value) = post(
        &app,
        Some(token),
        "/api/settings/skills/preview",
        json!({"source":{"source":source}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");
    let previews: Vec<SkillPreview> = serde_json::from_value(value).unwrap();
    assert_eq!(previews.len(), 1);
    assert_eq!(previews[0].description, "Installed in a test.");
    assert!(
        listed(&app, token, &name).await.is_none(),
        "a preview installs nothing"
    );

    let (status, value) = post(
        &app,
        Some(token),
        "/api/settings/skills/preview",
        json!({"source":{"source":"relative/folder"}}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{value}");
    let error = kanto_client::service::refusal_from_bytes(
        status.as_u16(),
        &serde_json::to_vec(&value).unwrap(),
    );
    assert!(error.to_string().contains("absolute path"), "{error}");
    assert!(!matches!(
        error,
        kanto_client::connection::ClientError::Conflict
    ));

    let install = json!({"request":{"source":source,"name":name,"scope":"personal","project_directory_id":"unavailable-project"}});
    let (status, value) = post(&app, Some(token), "/api/settings/skills/install", install).await;
    assert_eq!(status, StatusCode::OK, "{value}");
    let skill = listed(&app, token, &name).await.unwrap();
    assert!(skill.enabled);
    assert_eq!(skill.target.scope, SkillScope::Personal);
    assert!(skill.updatable);

    let (status, value) = post(
        &app,
        Some(token),
        "/api/settings/skills/enable",
        json!({"request":{"name":name,"enabled":false}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");
    assert!(!listed(&app, token, &name).await.unwrap().enabled);

    let (status, value) = post(
        &app,
        Some(token),
        "/api/settings/skills/transfer",
        json!({"request":{"name":name,"from":"personal","to":"project","project_directory_id":null,"remove_original":false}}),
    )
    .await;
    assert!(
        !status.is_success(),
        "copying into a project needs a project: {value}"
    );

    let target = json!({"target":{"name":name,"scope":"personal","project_directory_id":"unavailable-project"}});
    let (status, value) = post(
        &app,
        Some(token),
        "/api/settings/skills/update",
        target.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");
    let (status, value) = post(&app, Some(token), "/api/settings/skills/remove", target).await;
    assert_eq!(status, StatusCode::OK, "{value}");
    assert!(listed(&app, token, &name).await.is_none());
}

#[cfg(all(unix, feature = "server"))]
#[test]
fn skills_client_round_trips_every_scope_and_denies_another_users_project() {
    crate::test_directory::run_in_child(
        "KANTO_SKILLS_LIST_FIXTURE",
        "host::tests::skills::skills_client_round_trips_every_scope_and_denies_another_users_project",
        &[],
        |root| {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(check_skill_scopes(root))
        },
    );
}

#[cfg(all(unix, feature = "server"))]
async fn check_skill_scopes(home: &std::path::Path) {
    use kanto_client::{
        connection::ClientError,
        in_process::{InProcessBody, InProcessConnection},
        skills::SkillsConnection,
    };

    let personal_name = "fixture-personal";
    let personal_skill = home.join(".agents/skills").join(personal_name);
    std::fs::create_dir_all(&personal_skill).unwrap();
    std::fs::write(
        personal_skill.join("SKILL.md"),
        "---\nname: fixture-personal\ndescription: From the fixture home.\n---\nSteps.\n",
    )
    .unwrap();

    let (root, store, app) = app().await;
    let now = crate::auth::http::now().unwrap();
    // The installation owner was created first; the fixture's second admin
    // must not win the owner lookup's timestamp/ID ordering.
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('other','other','admin',true,$1,$1)")
        .bind(now)
        .execute(store.database.sqlite_pool().unwrap()).await.unwrap();
    let owner = store.identity().issue_session("owner", now).await.unwrap();
    let other = store.identity().issue_session("other", now).await.unwrap();
    let projects = kanto_runtime::projects::Projects::new(store.database.clone());
    let mut ids = Vec::new();
    for (session, name) in [(&owner, "allowed"), (&other, "denied")] {
        let principal = store
            .identity()
            .authenticate(&session.token, now)
            .await
            .unwrap()
            .unwrap();
        let path = root.join(name);
        let skill = path.join(".agents/skills/http-frame");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: http-frame\ndescription: From the project.\n---\nSteps.\n",
        )
        .unwrap();
        ids.push(
            projects
                .register(&principal, path.to_str().unwrap())
                .await
                .unwrap()
                .id,
        );
    }
    let client = InProcessConnection::from_dispatch(move |path, body, _| {
        let router = app.clone();
        let req = request(path, "POST", Some(&owner.token), &body.to_string());
        Box::pin(async move {
            let res = router.oneshot(req).await.unwrap();
            let status = res.status();
            let bytes = to_bytes(res.into_body(), 256 * 1024).await.unwrap();
            if status.is_success() {
                Ok(InProcessBody::from_bytes(bytes.to_vec()))
            } else {
                Err(kanto_client::service::refusal_from_bytes(
                    status.as_u16(),
                    &bytes,
                ))
            }
        })
    });

    let personal = client
        .list_skills(SkillListingScope::Personal.first_page())
        .await
        .unwrap();
    let [personal_entry] = personal.entries.as_slice() else {
        panic!("expected exactly one fixture personal skill");
    };
    assert_eq!(personal_entry.target.name, personal_name);
    assert_eq!(personal_entry.target.scope, SkillScope::Personal);
    assert!(personal.next_cursor.is_none());
    let allowed = SkillListingScope::Project(ids[0].clone());
    let project = client.list_skills(allowed.first_page()).await.unwrap();
    assert!(project.entries.contains(personal_entry));
    let target = project
        .entries
        .iter()
        .find(|entry| entry.target.name == "http-frame")
        .unwrap();
    assert_eq!(
        target.target.project_directory_id.as_deref(),
        Some(ids[0].as_str())
    );
    let mut request = SkillListingScope::AllProjects.first_page();
    request.limit = 1;
    let first = client.list_skills(request.clone()).await.unwrap();
    assert_eq!(
        first.entries.as_slice(),
        std::slice::from_ref(personal_entry)
    );
    request.cursor = Some(
        first
            .next_cursor
            .expect("the allowed project follows personal skills"),
    );
    let last = client.list_skills(request).await.unwrap();
    assert_eq!(last.entries.as_slice(), std::slice::from_ref(target));
    assert!(last.next_cursor.is_none());
    let denied = SkillListingScope::Project(ids[1].clone()).first_page();
    assert!(matches!(
        client.list_skills(denied).await,
        Err(ClientError::Refused { status: 400, .. })
    ));
}
