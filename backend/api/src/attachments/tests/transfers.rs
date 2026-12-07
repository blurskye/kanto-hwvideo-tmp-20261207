use super::probe::FixtureConnection;
use super::*;
use crate::resources::RuntimeResourceScope;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use kanto_client::{attachments::AttachmentConnection, connection::ClientError};
use serde_json::json;

async fn rpc<T: serde::de::DeserializeOwned>(
    client: &FixtureConnection,
    path: &'static str,
    value: serde_json::Value,
) -> Result<T, ClientError> {
    client.rpc(path, value).await
}
pub(super) async fn check_transfers(
    a: &FixtureConnection,
    b: &FixtureConnection,
    project: &str,
    second_project: &str,
    other_project: &str,
    resources: &crate::resources::RuntimeResources,
    principal: &kanto_runtime::identity::Principal,
) {
    let start = UploadStart {
        project_directory_id: project.into(),
        chat_id: None,
        name: "binary.bin".into(),
        content_type: "application/octet-stream".into(),
        size: 4,
    };
    let progress: UploadProgress = rpc(a, "/api/attachments/start", json!({"request": start}))
        .await
        .unwrap();
    let id = &progress.id;
    assert_eq!(progress.offset, 0);
    let append = |project: &str, offset: u64, bytes: &[u8]| json!({"project_directory_id":project,"id":id,"offset":offset,"data_base64":STANDARD.encode(bytes)});
    assert!(rpc::<UploadProgress>(
        b,
        "/api/attachments/append",
        append(other_project, 0, b"ab")
    )
    .await
    .is_err());
    assert!(matches!(
        rpc::<UploadProgress>(
            a,
            "/api/attachments/append",
            append(second_project, 0, b"ab")
        )
        .await,
        Err(ClientError::Forbidden)
    ));
    assert!(
        rpc::<UploadProgress>(a, "/api/attachments/append", append(project, 1, b"ab"))
            .await
            .is_err()
    );
    assert!(rpc::<Attachment>(
        a,
        "/api/attachments/finish",
        json!({"project_directory_id":project,"id":id})
    )
    .await
    .is_err());
    let rows = a.attachments(project.into()).await.unwrap();
    assert!(!rows.iter().any(|a| a.file.name == "binary.bin"));
    assert_eq!(
        rpc::<UploadProgress>(a, "/api/attachments/append", append(project, 0, b"ab"))
            .await
            .unwrap()
            .offset,
        2
    );
    assert!(
        rpc::<UploadProgress>(a, "/api/attachments/append", append(project, 0, b"ab"))
            .await
            .is_err()
    );
    assert!(
        rpc::<UploadProgress>(a, "/api/attachments/append", append(project, 2, b"too big"))
            .await
            .is_err()
    );
    assert!(rpc::<()>(
        b,
        "/api/attachments/cancel",
        json!({"project_directory_id":other_project,"id":id})
    )
    .await
    .is_err());
    assert!(matches!(
        rpc::<()>(
            a,
            "/api/attachments/cancel",
            json!({"project_directory_id":second_project,"id":id})
        )
        .await,
        Err(ClientError::Forbidden)
    ));
    assert_eq!(
        rpc::<UploadProgress>(a, "/api/attachments/append", append(project, 2, b"cd"))
            .await
            .unwrap()
            .offset,
        4
    );
    rpc::<()>(
        a,
        "/api/attachments/cancel",
        json!({"project_directory_id":project,"id":id}),
    )
    .await
    .unwrap();
    assert!(rpc::<Attachment>(
        a,
        "/api/attachments/finish",
        json!({"project_directory_id":project,"id":id})
    )
    .await
    .is_err());

    assert!(
        rpc::<UploadProgress>(b, "/api/attachments/start", json!({"request":start}))
            .await
            .is_err()
    );
    let mut large = start.clone();
    large.size = 4 * 1024 * 1024 * 1024;
    let upload: UploadProgress = rpc(a, "/api/attachments/start", json!({"request":large}))
        .await
        .unwrap();
    rpc::<()>(
        a,
        "/api/attachments/cancel",
        json!({"project_directory_id":project,"id":upload.id}),
    )
    .await
    .unwrap();
    let mut concurrent = Vec::new();
    for _ in 0..4 {
        concurrent.push(
            rpc::<UploadProgress>(a, "/api/attachments/start", json!({"request":start}))
                .await
                .unwrap()
                .id,
        );
    }
    assert!(
        rpc::<UploadProgress>(a, "/api/attachments/start", json!({"request":start}))
            .await
            .is_err()
    );
    for id in concurrent {
        rpc::<()>(
            a,
            "/api/attachments/cancel",
            json!({"project_directory_id":project,"id":id}),
        )
        .await
        .unwrap();
    }

    // Beyond the removed product limit, without raising any transport envelope.
    let bytes = (0..(32 * 1024 * 1024 + 7))
        .map(|n| (n % 251) as u8)
        .collect::<Vec<_>>();
    let upload = a
        .upload_attachment_stream(
            UploadStart {
                project_directory_id: project.into(),
                chat_id: None,
                name: "above-25MiB.mp4".into(),
                content_type: "application/octet-stream".into(),
                size: bytes.len() as u64,
            },
            |offset| {
                let offset = offset as usize;
                let end = (offset + ATTACHMENT_CHUNK_BYTES).min(bytes.len());
                std::future::ready(Ok(bytes[offset..end].to_vec()))
            },
            |_| true,
        )
        .await
        .unwrap();
    assert_eq!(upload.file.size, bytes.len() as u64);
    assert_eq!(upload.file.content_type, "video/mp4");
    let mut run: crate::agent_runtime::AdmittedRunRequest = serde_json::from_value(json!({"prompt":"owned fixture","execution_principal":principal.user_id(),"workspace_id":project,"attachment_ids":[upload.file.id]})).unwrap();
    let (chunk, overflow) = resources
        .scope(async {
            run.install_authorized_attachments(
                kanto_runtime::attachments::service::freeze(
                    &resources.store.database,
                    &resources.data_dir,
                    &resources.handles.blobs,
                    principal,
                    &run,
                    true,
                )
                .await
                .unwrap(),
            );
            // Whole-buffer native image input is bounded independently of Saved
            // file storage. Large binary tools use the paged base64 reader below.
            assert!(kanto_runtime::attachments::service::run_bytes(
                &resources.store.database,
                &resources.data_dir,
                &resources.handles.blobs,
                &run,
                &upload.file.id
            )
            .await
            .is_err());
            assert!(kanto_runtime::attachments::service::run_text(
                &resources.store.database,
                &resources.data_dir,
                &resources.handles.blobs,
                &run,
                None,
                &upload.file.id,
                0
            )
            .await
            .is_err());
            let chunk: serde_json::Value = serde_json::from_str(
                &kanto_runtime::attachments::service::run_base64(
                    &resources.store.database,
                    &resources.data_dir,
                    &resources.handles.blobs,
                    &run,
                    None,
                    &upload.file.id,
                    0,
                )
                .await
                .unwrap(),
            )
            .unwrap();
            let overflow = kanto_runtime::attachments::service::run_base64(
                &resources.store.database,
                &resources.data_dir,
                &resources.handles.blobs,
                &run,
                None,
                &upload.file.id,
                u64::MAX,
            )
            .await;
            (chunk, overflow)
        })
        .await;
    assert_eq!(
        STANDARD.decode(chunk["data"].as_str().unwrap()).unwrap(),
        bytes[..16 * 1024]
    );
    assert_eq!(chunk["next_offset"], 16 * 1024);
    assert_eq!(chunk["eof"], false);
    assert!(overflow.is_err());
    let utf16_xml = [0xff, 0xfe]
        .into_iter()
        .chain("<feed/>".encode_utf16().flat_map(u16::to_le_bytes))
        .collect::<Vec<_>>();
    for (name, media, data, text) in [
        ("a.pdf", "application/pdf", &b"%PDF-1.7\0\xff"[..], None),
        ("a.mp3", "audio/mpeg", &b"ID3\0\xff"[..], None),
        ("a.zip", "application/zip", &b"PK\x03\x04\xff"[..], None),
        (
            "a.atom",
            "application/atom+xml",
            &b"<feed/>"[..],
            Some("<feed/>"),
        ),
        ("a.atom", "application/atom+xml", utf16_xml.as_slice(), None),
    ] {
        let supplied_type = if media == "application/atom+xml" {
            media
        } else {
            "application/octet-stream"
        };
        let uploaded = a
            .upload_attachment(UploadAttachment {
                project_directory_id: project.into(),
                chat_id: None,
                name: name.into(),
                content_type: supplied_type.into(),
                data_base64: STANDARD.encode(data),
            })
            .await
            .unwrap();
        assert_eq!(uploaded.file.content_type, media);
        run = fixture_attachment_selection(&run, vec![uploaded.file.id.clone()]);
        resources
            .scope(async {
                run.install_authorized_attachments(
                    kanto_runtime::attachments::service::freeze(
                        &resources.store.database,
                        &resources.data_dir,
                        &resources.handles.blobs,
                        principal,
                        &run,
                        true,
                    )
                    .await
                    .unwrap(),
                );
                assert_eq!(
                    kanto_runtime::attachments::service::run_bytes(
                        &resources.store.database,
                        &resources.data_dir,
                        &resources.handles.blobs,
                        &run,
                        &uploaded.file.id
                    )
                    .await
                    .unwrap(),
                    data
                );
                let page = kanto_runtime::attachments::service::run_text(
                    &resources.store.database,
                    &resources.data_dir,
                    &resources.handles.blobs,
                    &run,
                    None,
                    &uploaded.file.id,
                    0,
                )
                .await;
                if let Some(text) = text {
                    assert_eq!(page.unwrap(), text);
                } else {
                    assert!(page
                        .unwrap_err()
                        .to_string()
                        .contains("request encoding base64"));
                    if media == "application/atom+xml" {
                        let chunk = kanto_runtime::attachments::service::run_base64(
                            &resources.store.database,
                            &resources.data_dir,
                            &resources.handles.blobs,
                            &run,
                            None,
                            &uploaded.file.id,
                            0,
                        )
                        .await
                        .unwrap();
                        let chunk: serde_json::Value = serde_json::from_str(&chunk).unwrap();
                        assert_eq!(
                            STANDARD.decode(chunk["data"].as_str().unwrap()).unwrap(),
                            data
                        );
                    }
                }
            })
            .await;
    }
    let mut pins = vec![upload.file.id.clone()];
    for index in 0..20 {
        let file = a
            .upload_attachment(UploadAttachment {
                project_directory_id: project.into(),
                chat_id: None,
                name: format!("many-{index}.txt"),
                content_type: "text/plain".into(),
                data_base64: STANDARD.encode(b"many files"),
            })
            .await
            .unwrap();
        pins.push(file.file.id);
    }
    run = fixture_attachment_selection(&run, pins);
    resources
        .scope(async {
            run.install_authorized_attachments(
                kanto_runtime::attachments::service::freeze(
                    &resources.store.database,
                    &resources.data_dir,
                    &resources.handles.blobs,
                    principal,
                    &run,
                    true,
                )
                .await
                .unwrap(),
            );
        })
        .await;
    assert_eq!(run.authorized_attachments().len(), 21);
    assert!(
        run.authorized_attachments()
            .iter()
            .map(|a| a.file.size)
            .sum::<u64>()
            > 25 * 1024 * 1024
    );
    // Document providers may have no declared length; EOF determines publication.
    let unknown = a
        .upload_attachment_stream(
            UploadStart {
                size: 0,
                name: "unknown-size.bin".into(),
                ..start.clone()
            },
            |offset| {
                std::future::ready(Ok(if offset == 0 {
                    vec![0, 255, 4]
                } else {
                    Vec::new()
                }))
            },
            |_| true,
        )
        .await
        .unwrap();
    assert_eq!(unknown.file.size, 3);
    let empty = a
        .upload_attachment_stream(
            UploadStart {
                size: 0,
                name: "empty".into(),
                content_type: "text/plain;\tcharset=utf-8".into(),
                ..start
            },
            |_| std::future::ready(Ok(Vec::new())),
            |_| true,
        )
        .await
        .unwrap();
    assert_eq!(empty.file.size, 0);
    assert_eq!(empty.file.content_type, "text/plain");
    assert!(a
        .attachment_chunk(project.into(), empty.file.id, 0)
        .await
        .unwrap()
        .bytes
        .is_empty());
    assert_eq!(
        std::fs::read_dir(resources.data_dir.join("attachment-staging"))
            .unwrap()
            .count(),
        0,
        "Staging has no named partial files"
    );
    let image = a.upload_attachment(UploadAttachment {
        project_directory_id: project.into(), chat_id: None, name: "green.png".into(), content_type: "image/png".into(),
        data_base64: "iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAYAAADED76LAAAAEklEQVR4nGOQ2+f2Hx9mGBkKAADCiEH62MCDAAAAAElFTkSuQmCC".into(),
    }).await.unwrap();
    let preview = a
        .attachment_preview(project.into(), image.file.id.clone(), false)
        .await
        .unwrap();
    assert_eq!(preview.id, image.file.id);
    let png = STANDARD.decode(preview.png_base64.unwrap()).unwrap();
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert!(png.len() < ATTACHMENT_PREVIEW_BYTES);
    assert!(b
        .attachment_preview(other_project.into(), image.file.id.clone(), true)
        .await
        .is_err());
    assert!(b
        .attachment_preview(project.into(), image.file.id.clone(), true)
        .await
        .is_err());
    a.retire_attachment(project.into(), image.file.id.clone())
        .await
        .unwrap();
    assert!(a
        .attachment_preview(project.into(), image.file.id, true)
        .await
        .is_err());
    println!("Streamed transfer: 32 MiB + 7, 21-file admission, unknown/empty length, exact binary integrity and bounded reads; ownership, cancellation, publication, replay/offset/length and path-integrity checks passed. No media inference.");
}
