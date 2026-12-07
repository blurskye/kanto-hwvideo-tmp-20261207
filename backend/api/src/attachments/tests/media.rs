use super::*;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use kanto_client::attachments::AttachmentConnection;

pub(super) async fn check_media(
    a: &kanto_client::http::HttpConnection,
    origin: &str,
    runtime: &str,
    token: &str,
    other_token: &str,
    project: &str,
) {
    let bytes: Vec<u8> = (0..ATTACHMENT_CHUNK_BYTES * 2 + 137)
        .map(|i| (i % 251) as u8)
        .collect();
    let file = a
        .upload_attachment(UploadAttachment {
            project_directory_id: project.into(),
            chat_id: None,
            name: "range-fixture.mp4".into(),
            content_type: "video/mp4".into(),
            data_base64: STANDARD.encode(&bytes),
        })
        .await
        .unwrap();
    let binding = kanto_runtime::identity::session_binding(token);
    let url = format!(
        "{origin}/media/attachments/{runtime}/{binding}/{project}/{}",
        file.file.id
    );
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .unwrap();
    let get = |url: String, credential: &str| {
        http.get(url)
            .header("cookie", format!("kanto_session={credential}"))
    };
    let first = get(url.clone(), token)
        .header("range", "bytes=0-")
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), 206);
    assert_eq!(first.headers()["cache-control"], "private, no-store");
    assert_eq!(first.headers()["content-type"], "video/mp4");
    assert_eq!(
        first.headers()["content-range"].to_str().unwrap(),
        format!("bytes 0-{}/{}", bytes.len() - 1, bytes.len())
    );
    assert_eq!(first.bytes().await.unwrap().as_ref(), bytes.as_slice());
    let seek = get(url.clone(), token)
        .header("range", "bytes=270000-270127")
        .send()
        .await
        .unwrap();
    assert_eq!(seek.status(), 206);
    assert_eq!(seek.bytes().await.unwrap().as_ref(), &bytes[270000..270128]);
    let suffix = ATTACHMENT_CHUNK_BYTES + 137;
    let tail = get(url.clone(), token)
        .header("range", format!("bytes=-{suffix}"))
        .send()
        .await
        .unwrap();
    assert_eq!(tail.status(), 206);
    assert_eq!(
        tail.headers()["content-range"].to_str().unwrap(),
        format!(
            "bytes {}-{}/{}",
            bytes.len() - suffix,
            bytes.len() - 1,
            bytes.len()
        )
    );
    assert_eq!(
        tail.bytes().await.unwrap().as_ref(),
        &bytes[bytes.len() - suffix..]
    );
    let whole = get(url.clone(), token).send().await.unwrap();
    assert_eq!(whole.status(), 200);
    assert_eq!(whole.bytes().await.unwrap().as_ref(), bytes.as_slice());
    let invalid = get(url.clone(), token)
        .header("range", "bytes=999999999-")
        .send()
        .await
        .unwrap();
    assert_eq!(invalid.status(), 416);
    assert_eq!(
        get(url.clone(), other_token).send().await.unwrap().status(),
        412,
        "ambient credentials cannot replace the captured session"
    );
    let cross = url.replace(
        &binding,
        &kanto_runtime::identity::session_binding(other_token),
    );
    assert_eq!(
        get(cross, other_token).send().await.unwrap().status(),
        403,
        "correct session still needs resource ownership"
    );
    assert_eq!(
        get(url.replace(runtime, "wrong-runtime"), token)
            .send()
            .await
            .unwrap()
            .status(),
        412
    );
    assert_eq!(http.get(&url).send().await.unwrap().status(), 307);
    a.retire_attachment(project.into(), file.file.id)
        .await
        .unwrap();
    assert_eq!(get(url, token).send().await.unwrap().status(), 403);
}
