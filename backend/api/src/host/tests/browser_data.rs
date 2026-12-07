use super::*;
use kanto_contracts::browser::{BrowserProfiles, BrowserResult, ClearedBrowsingData};

#[tokio::test]
async fn browser_settings_lists_only_the_verified_owners_profile_paths() {
    use kanto_contracts::browser::BrowserProfiles;
    let (root, store, app) = app().await;
    let token = store
        .identity()
        .issue_session("owner", crate::auth::http::now().unwrap())
        .await
        .unwrap()
        .token;
    let path = "/api/browser/profiles";
    let denied = app
        .clone()
        .oneshot(request(path, "POST", None, "{}"))
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
    let response = app
        .oneshot(request(path, "POST", Some(&token), "{}"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let roster: BrowserResult<BrowserProfiles> =
        serde_json::from_slice(&to_bytes(response.into_body(), 8192).await.unwrap()).unwrap();
    let roster = roster.unwrap();
    assert!(!roster.profiles.is_empty());
    for profile in roster.profiles {
        let expected = kanto_runtime::browser::profiles::dirs(&root, "owner", &profile.id).profile;
        assert_eq!(profile.folder_path.as_deref(), expected.to_str());
    }
}

#[tokio::test]
async fn clear_browser_data_is_scoped_to_the_verified_owner() {
    let (root, store, app) = app().await;
    let token = store
        .identity()
        .issue_session("owner", crate::auth::http::now().unwrap())
        .await
        .unwrap()
        .token;
    let response = app
        .clone()
        .oneshot(request("/api/browser/profiles", "POST", Some(&token), "{}"))
        .await
        .unwrap();
    let roster: BrowserResult<BrowserProfiles> =
        serde_json::from_slice(&to_bytes(response.into_body(), 8192).await.unwrap()).unwrap();
    let profile = roster.unwrap().default_profile;
    let history = |owner| kanto_runtime::browser::profiles::dirs(&root, owner, &profile).profile;
    let mine = history("owner");
    let foreign = history("other-owner");
    for dir in [&mine, &foreign] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("places.sqlite"), "history").unwrap();
        std::fs::write(dir.join("cookies.sqlite"), "saved").unwrap();
    }

    let path = "/api/browser/data/clear";
    let unauthenticated = app
        .clone()
        .oneshot(request(path, "POST", None, "{}"))
        .await
        .unwrap();
    assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);
    assert!(mine.join("places.sqlite").exists());
    let response = app
        .oneshot(request(path, "POST", Some(&token), "{}"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), 4096).await.unwrap();
    let result: BrowserResult<ClearedBrowsingData> = serde_json::from_slice(&body).unwrap();
    assert_eq!(result.unwrap().profiles, 1);
    assert!(!mine.join("places.sqlite").exists());
    assert!(mine.join("cookies.sqlite").exists());
    assert!(foreign.join("places.sqlite").exists());
}
