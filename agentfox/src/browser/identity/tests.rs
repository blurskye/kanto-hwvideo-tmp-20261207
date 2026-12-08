use super::*;
use std::os::unix::fs::PermissionsExt;

async fn fixture(root: &Path, owner: &str, id: &str, account: &str) -> BrowserSessionRegistry {
    let profile_root = root.join("profiles");
    prepare_private_directory(&profile_root).unwrap();
    let profile = account_root(&profile_root, owner).join(account);
    prepare_private_directory(&profile).unwrap();
    let registry = BrowserSessionRegistry::with_scripted_session_for_test(
        profile_root,
        id,
        ScriptedBidi::new([]),
    )
    .await;
    let mut sessions = registry.sessions.lock().await;
    let mut session = sessions
        .remove(&session_key(LOCAL_SESSION_OWNER, id))
        .unwrap();
    let data = Arc::get_mut(&mut session).unwrap();
    data.profile = profile;
    data.account = Some(account.into());
    sessions.insert(session_key(owner, id), session);
    drop(sessions);
    registry
}

async fn command(
    registry: &BrowserSessionRegistry,
    owner: &str,
    id: &str,
    command: &str,
    payload: Value,
) -> Result<Value, DaemonError> {
    let invocation =
        crate::capabilities::prepare_native_invocation(command, &payload).map_err(bad_request)?;
    registry
        .execute_admitted_for(owner, id, command, invocation)
        .await
}

#[tokio::test]
async fn reuse_rejects_wrong_account_profile_and_launch_settings_before_browser_io() {
    let root = std::env::temp_dir().join(format!("agentfox-identity-{}", uuid4()));
    let registry = fixture(&root, LOCAL_SESSION_OWNER, "task", "work").await;
    for name in ["open", "goto", "navigate", "session"] {
        let mut payload = json!({"launch_options":{"account":"personal"}});
        if name == "session" {
            payload["action"] = json!("open");
        }
        let error = command(&registry, LOCAL_SESSION_OWNER, "task", name, payload)
            .await
            .unwrap_err();
        assert_eq!(error.status, 409, "{name}: {error}");
        assert_eq!(error.details.unwrap()["identity"]["account"], "work");
    }
    let profile = root.join("restore/work");
    for options in [
        json!({}),
        json!({"account":"work"}),
        json!({"user_data_dir":profile}),
        json!({"headless":true}),
    ] {
        let result = command(
            &registry,
            LOCAL_SESSION_OWNER,
            "task",
            "session",
            json!({"action":"open","launch_options":options}),
        )
        .await
        .unwrap();
        assert_eq!(result["identity"]["account"], "work");
        assert_eq!(result["identity"]["profile"], json!(profile));
        assert_eq!(result["identity"]["session"], "task");
    }
    for options in [
        json!({"user_data_dir":root.join("other")}),
        json!({"headless":false}),
        json!({"web_push":true}),
    ] {
        assert_eq!(
            command(
                &registry,
                LOCAL_SESSION_OWNER,
                "task",
                "session",
                json!({"action":"open","launch_options":options})
            )
            .await
            .unwrap_err()
            .status,
            409
        );
    }
    let error = command(
        &registry,
        LOCAL_SESSION_OWNER,
        "second",
        "session",
        json!({"action":"open","launch_options":{"account":"work"}}),
    )
    .await
    .unwrap_err();
    assert_eq!(error.status, 409);
    assert!(error.message.contains("profile in use"));
    let link = root.join("link");
    std::os::unix::fs::symlink(&profile, &link).unwrap();
    assert_eq!(
        command(
            &registry,
            LOCAL_SESSION_OWNER,
            "task",
            "session",
            json!({"action":"open","launch_options":{"user_data_dir":link}})
        )
        .await
        .unwrap_err()
        .status,
        400
    );
    assert!(
        !root.join("restore/personal").exists(),
        "mismatched open must not create an account"
    );
    drop(registry);
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn inventory_is_shared_bounded_and_owner_scoped() {
    let root = std::env::temp_dir().join(format!("agentfox-inventory-{}", uuid4()));
    let registry = fixture(&root, LOCAL_SESSION_OWNER, "task", "work").await;
    prepare_private_directory(&root.join("restore/personal")).unwrap();
    prepare_private_directory(&root.join("profiles/retained")).unwrap();
    let remote_account = account_root(&registry.profile_root, "oauth-user").join("work");
    prepare_private_directory(&remote_account).unwrap();
    std::os::unix::fs::symlink(root.join("restore/work"), root.join("restore/linked")).unwrap();
    prepare_private_directory(&root.join("restore/public")).unwrap();
    fs::set_permissions(
        root.join("restore/public"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let all = command(
        &registry,
        LOCAL_SESSION_OWNER,
        "default",
        "identity",
        json!({}),
    )
    .await
    .unwrap();
    assert_eq!(all["counts"], json!({"total":3,"active":1,"inactive":2}));
    assert_eq!(all["truncated"], false);
    let active = command(
        &registry,
        LOCAL_SESSION_OWNER,
        "default",
        "identity",
        json!({"filter":"active"}),
    )
    .await
    .unwrap();
    assert_eq!(active["identities"][0]["account"], "work");
    assert_eq!(active["identities"][0]["sessions"], json!(["task"]));
    let remote = command(&registry, "oauth-user", "default", "identity", json!({}))
        .await
        .unwrap();
    assert_eq!(remote["counts"]["total"], 1);
    assert_eq!(remote["identities"][0]["profile"], json!(remote_account));
    assert_eq!(remote["identities"][0]["active"], false);
    let empty = command(&registry, "oauth-other", "default", "identity", json!({}))
        .await
        .unwrap();
    assert_eq!(empty["counts"]["total"], 0);
    // Explicit profiles opened through any adapter leave a shared, private marker.
    let session = registry
        .sessions
        .lock()
        .await
        .get(&session_key(LOCAL_SESSION_OWNER, "task"))
        .unwrap()
        .clone();
    registry.record_profile(&session).unwrap();
    assert_eq!(fs::read_dir(root.join("identities")).unwrap().count(), 1);
    for index in 0..MAX_IDENTITIES {
        prepare_private_directory(&root.join(format!("restore/extra-{index}"))).unwrap();
    }
    assert_eq!(
        registry
            .identities_for(LOCAL_SESSION_OWNER, "all")
            .await
            .unwrap()["truncated"],
        true
    );
    drop(session);
    drop(registry);
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn oauth_session_info_and_close_cannot_target_another_owner() {
    let root = std::env::temp_dir().join(format!("agentfox-owner-lifecycle-{}", uuid4()));
    let registry = fixture(&root, "oauth-first", "task", "work").await;
    let other = fixture(&root, "oauth-second", "task", "work").await;
    registry
        .sessions
        .lock()
        .await
        .extend(other.sessions.lock().await.drain());
    let one = command(
        &registry,
        "oauth-first",
        "task",
        "session",
        json!({"action":"info"}),
    )
    .await
    .unwrap();
    let two = command(
        &registry,
        "oauth-second",
        "task",
        "session",
        json!({"action":"info"}),
    )
    .await
    .unwrap();
    assert_ne!(one["session"]["profile"], two["session"]["profile"]);
    assert_eq!(
        command(
            &registry,
            "oauth-third",
            "task",
            "session",
            json!({"action":"info"})
        )
        .await
        .unwrap_err()
        .status,
        404
    );
    assert_eq!(
        command(
            &registry,
            "oauth-third",
            "task",
            "session",
            json!({"action":"close"})
        )
        .await
        .unwrap_err()
        .status,
        404
    );
    assert_eq!(
        command(
            &registry,
            "oauth-first",
            "task",
            "session",
            json!({"action":"open","launch_options":{"user_data_dir":root}})
        )
        .await
        .unwrap_err()
        .status,
        400
    );
    // This fixture tests registry isolation, not transport shutdown (covered by lifecycle tests).
    registry
        .sessions
        .lock()
        .await
        .get(&session_key("oauth-first", "task"))
        .unwrap()
        .state
        .lock()
        .await
        .browser
        .take();
    let closed = command(
        &registry,
        "oauth-first",
        "task",
        "session",
        json!({"action":"close"}),
    )
    .await
    .unwrap();
    assert_eq!(closed["identity"]["account"], "work");
    assert_eq!(closed["profileRetained"], true);
    assert!(Path::new(one["session"]["profile"].as_str().unwrap()).is_dir());
    assert_eq!(
        command(
            &registry,
            "oauth-first",
            "task",
            "session",
            json!({"action":"list"})
        )
        .await
        .unwrap()["sessions"],
        json!([])
    );
    assert_eq!(
        command(
            &registry,
            "oauth-second",
            "task",
            "session",
            json!({"action":"list"})
        )
        .await
        .unwrap()["sessions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    drop(registry);
    drop(other);
    fs::remove_dir_all(root).unwrap();
}
