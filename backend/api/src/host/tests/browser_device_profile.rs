use super::*;
use kanto_contracts::device_profile::BrowserDeviceProfile;
use serde_json::json;

#[tokio::test]
async fn browser_device_profiles_require_sign_in_and_keep_devices_separate() {
    let (_root, store, app) = app().await;
    let now = crate::auth::http::now().unwrap();
    let token = store
        .identity()
        .issue_session("owner", now)
        .await
        .unwrap()
        .token;
    let renewed = store
        .identity()
        .issue_session("owner", now)
        .await
        .unwrap()
        .token;
    let desk = "a1".repeat(16);
    let phone = "b2".repeat(16);
    let read = "/api/app/device-profile/read";
    let save = "/api/app/device-profile/save";
    let payload = json!({"device_key":desk}).to_string();
    let response = app
        .clone()
        .oneshot(request(read, "POST", None, &payload))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let response = app
        .clone()
        .oneshot(request(read, "POST", Some(&token), &payload))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let initial: BrowserDeviceProfile =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(initial, BrowserDeviceProfile::default());

    let picture = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNgZGIGAAAOAAfXb+R4AAAAAElFTkSuQmCC";
    let edit = json!({"request":{"device_key":desk,"expected_revision":0,"name":" Desk ","picture":picture}}).to_string();
    let response = app
        .clone()
        .oneshot(request(save, "POST", Some(&token), &edit))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let saved: BrowserDeviceProfile =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(
        (
            saved.revision,
            saved.name.as_str(),
            saved.picture.as_deref()
        ),
        (1, "Desk", Some(picture))
    );

    let response = app
        .clone()
        .oneshot(request(save, "POST", Some(&renewed), &edit))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let clear =
        json!({"request":{"device_key":desk,"expected_revision":1,"name":"Desk","picture":null}})
            .to_string();
    let response = app
        .clone()
        .oneshot(request(save, "POST", Some(&renewed), &clear))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    for (key, expected) in [
        (phone, BrowserDeviceProfile::default()),
        (
            desk,
            BrowserDeviceProfile {
                revision: 2,
                name: "Desk".into(),
                picture: None,
            },
        ),
    ] {
        let payload = json!({"device_key":key}).to_string();
        let response = app
            .clone()
            .oneshot(request(read, "POST", Some(&renewed), &payload))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let current: BrowserDeviceProfile =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(current, expected);
    }
}
