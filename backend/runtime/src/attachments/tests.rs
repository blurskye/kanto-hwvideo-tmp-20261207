use super::{
    blob_store::BlobLocation,
    service::{publish_prepared, Prepared},
    Failure,
};
use crate::identity::Principal;
use crate::storage::db::queries::attachments::*;
use crate::storage::db::test_support::seed_attachment;
use crate::storage::db::Database;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use kanto_contracts::attachments::{Attachment, StoredAttachment};
use sha2::Digest;

pub(crate) async fn upload(
    database: &Database,
    data_dir: &std::path::Path,
    blobs: &super::blob_store::BlobStore,
    principal: &Principal,
    request: kanto_contracts::attachments::UploadAttachment,
) -> anyhow::Result<Attachment> {
    let prepared = super::service::stage_bytes(
        database,
        data_dir,
        blobs,
        principal,
        kanto_contracts::attachments::UploadStart {
            project_directory_id: request.project_directory_id,
            chat_id: request.chat_id,
            name: request.name,
            content_type: request.content_type,
            size: 0,
        },
        move || {
            STANDARD
                .decode(request.data_base64)
                .map_err(|_| Failure::Invalid.into())
        },
    )
    .await?;
    publish_prepared(database, principal, prepared, None).await
}

async fn retire_scoped_attachment(
    db: &Database,
    principal: &str,
    directory: &str,
    id: &str,
) -> anyhow::Result<()> {
    let mut tx = db.write_transaction().await?;
    retire_scoped_attachment_in(&mut tx, principal, directory, id).await?;
    tx.commit().await
}

#[tokio::test]
async fn oversized_projections_skip_the_backing_blob() {
    let db = database().await;
    crate::storage::db::migrations::canonical::migrate(&db)
        .await
        .unwrap();
    crate::storage::db::test_support::seed_user(&db, "owner").await;
    sqlx::query("insert into workspaces(id,principal_id,label,path,device,inode) values('proj','owner','proj','proj','1','1')")
        .execute(db.sqlite_pool().unwrap()).await.unwrap();
    let root =
        std::env::temp_dir().join(format!("kanto-oversized-preview-{}", uuid::Uuid::new_v4()));
    let blobs = super::blob_store::BlobStore::new(root.join("blobs")).unwrap();
    let principal = Principal::verified("owner".into(), "admin".into());
    for content_type in ["image/png", "video/mp4"] {
        let mut a = attachment("att_large", "proj");
        a.file.content_type = content_type.into();
        a.file.size = super::preview::MAX_INPUT_BYTES + 1;
        insert_scoped(
            &db,
            "owner",
            &a,
            BlobPointer {
                backend_id: "embedded",
                object_key: "missing-blob",
                stored_size: 0,
            },
        )
        .await
        .unwrap();
        for expanded in [false, true] {
            assert!(super::service::preview(
                &db, &root, &blobs, &principal, "proj", &a.file.id, expanded
            )
            .await
            .unwrap()
            .png_base64
            .is_none());
        }
        assert!(
            super::service::read_bytes(&db, &root, &blobs, &principal, "proj", &a.file.id, 0)
                .await
                .is_err()
        );
        sqlx::query("delete from attachment_scopes where id='att_large'")
            .execute(db.sqlite_pool().unwrap())
            .await
            .unwrap();
        sqlx::query("delete from attachments where id='att_large'")
            .execute(db.sqlite_pool().unwrap())
            .await
            .unwrap();
    }
    assert!(!root.join("attachment-staging").exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn omitted_history_never_replays_bytes_and_selected_missing_images_are_refused() {
    use kanto_contracts::providers::wire::{ChatContentPart, ChatMessage, ChatRole};
    let db = database().await;
    migrate_attachments(&db).await.unwrap();
    migrate_attachment_scopes(&db).await.unwrap();
    store_inline(&db, "att_old", "proj").await;
    retire_scoped_attachment(&db, "owner", "proj", "att_old")
        .await
        .unwrap();
    let root = std::env::temp_dir().join(format!(
        "kanto-retired-image-{:032x}",
        rand::random::<u128>()
    ));
    let blobs = super::blob_store::BlobStore::new(root.join("blobs")).unwrap();
    let mut request: crate::runs::context::AdmittedRunRequest = serde_json::from_value(
        serde_json::json!({"prompt":"next", "execution_principal":"owner", "workspace_id":"proj"}),
    )
    .unwrap();
    let mut message = ChatMessage::text(ChatRole::User, "old image");
    message.content_parts.push(ChatContentPart::ImageUrl {
        url: "attachment://att_old".into(),
    });
    let original = message.clone();
    crate::runs::coordinator::hydrate_attachment_parts(&db, &root, &blobs, &request, &mut message)
        .await
        .unwrap();
    assert!(message.content_parts.is_empty());
    request.attachment_ids.push("att_old".into());
    assert!(crate::runs::coordinator::hydrate_attachment_parts(
        &db,
        &root,
        &blobs,
        &request,
        &mut original.clone(),
    )
    .await
    .is_err());
    request.attachment_ids.clear();
    store_inline(&db, "att_live", "proj").await;
    let mut live = original;
    live.content_parts = vec![ChatContentPart::ImageUrl {
        url: "attachment://att_live".into(),
    }];
    crate::runs::coordinator::hydrate_attachment_parts(&db, &root, &blobs, &request, &mut live)
        .await
        .unwrap();
    assert!(
        live.content_parts.is_empty(),
        "unapproved history must not replay bytes"
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn five_distinct_historical_binaries_defer_decoding_until_read() {
    let db = database().await;
    crate::storage::db::migrations::canonical::migrate(&db)
        .await
        .unwrap();
    crate::storage::db::test_support::seed_user(&db, "owner").await;
    sqlx::query("insert into workspaces(id,principal_id,label,path,device,inode) values('proj','owner','proj','proj','1','1')")
        .execute(db.sqlite_pool().unwrap()).await.unwrap();
    let chat = crate::storage::db::queries::conversations::create_chat(&db, "binaries")
        .await
        .unwrap();
    let root = std::env::temp_dir().join(format!("kanto-binary-history-{}", uuid::Uuid::new_v4()));
    let blobs = super::blob_store::BlobStore::new(root.join("blobs")).unwrap();
    let principal = Principal::verified("owner".into(), "admin".into());
    let mut files = Vec::new();
    let mut hashes = std::collections::BTreeSet::new();
    use base64::Engine as _;
    for byte in 0..5u8 {
        let a = upload(
            &db,
            &root,
            &blobs,
            &principal,
            kanto_contracts::attachments::UploadAttachment {
                project_directory_id: "proj".into(),
                chat_id: Some(chat),
                name: "data.bin".into(),
                content_type: "application/octet-stream".into(),
                data_base64: base64::engine::general_purpose::STANDARD.encode(vec![byte; 1024]),
            },
        )
        .await
        .unwrap();
        hashes.insert(a.sha256);
        let (_, _, _, _, key, _) = attachment_payload_metadata(&db, &a.file.id, 0)
            .await
            .unwrap()
            .unwrap();
        // A reference-only admission cannot touch even an unreadable backing object.
        std::fs::write(blobs.root().join(key.unwrap()), b"invalid compressed data").unwrap();
        files.push(a.file);
    }
    assert_eq!(hashes.len(), 5);
    sqlx::query(
        "insert into messages(chat_id,role,content,attachments_json) values($1,'user','files',$2)",
    )
    .bind(chat)
    .bind(serde_json::to_string(&files).unwrap())
    .execute(db.sqlite_pool().unwrap())
    .await
    .unwrap();
    let request: crate::runs::context::AdmittedRunRequest = serde_json::from_value(
        serde_json::json!({"prompt":"next", "execution_principal":"owner", "workspace_id":"proj", "chat_id":chat})
    ).unwrap();
    for _ in 0..2 {
        assert_eq!(
            super::service::freeze(&db, &root, &blobs, &principal, &request, true)
                .await
                .unwrap()
                .len(),
            5
        );
    }
    assert!(
        super::service::read_bytes(&db, &root, &blobs, &principal, "proj", &files[0].id, 0)
            .await
            .is_err()
    );
    retire_scoped_attachment(&db, "owner", "proj", &files[0].id)
        .await
        .unwrap();
    assert_eq!(
        super::service::freeze(&db, &root, &blobs, &principal, &request, true)
            .await
            .unwrap()
            .len(),
        4
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn freeze_uses_checkpoint_references_instead_of_archived_images() {
    use kanto_contracts::providers::wire::{ChatContentPart, ChatMessage, ChatRole};
    let db = database().await;
    crate::storage::db::migrations::canonical::migrate(&db)
        .await
        .unwrap();
    crate::storage::db::test_support::seed_user(&db, "owner").await;
    sqlx::query("insert into workspaces(id,principal_id,label,path,device,inode) values('proj','owner','proj','proj','1','1')")
        .execute(db.sqlite_pool().unwrap()).await.unwrap();
    let chat = crate::storage::db::queries::conversations::create_chat(&db, "images")
        .await
        .unwrap();
    let root =
        std::env::temp_dir().join(format!("kanto-checkpoint-files-{}", uuid::Uuid::new_v4()));
    let blobs = super::blob_store::BlobStore::new(root.join("blobs")).unwrap();
    let principal = Principal::verified("owner".into(), "admin".into());
    let image = image::DynamicImage::new_rgb8(1, 1);
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).unwrap();
    use base64::Engine as _;
    let png = png.into_inner();
    let image_upload = |bytes: &[u8]| kanto_contracts::attachments::UploadAttachment {
        project_directory_id: "proj".into(),
        chat_id: Some(chat),
        name: "image.png".into(),
        content_type: "image/png".into(),
        data_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
    };
    let uploaded = upload(&db, &root, &blobs, &principal, image_upload(&png))
        .await
        .unwrap();
    let damaged = upload(&db, &root, &blobs, &principal, image_upload(&png[..12]))
        .await
        .unwrap();
    let mut selected: crate::runs::context::AdmittedRunRequest = serde_json::from_value(
        serde_json::json!({"prompt":"next", "execution_principal":"owner", "workspace_id":"proj"}),
    )
    .unwrap();
    selected.attachment_ids = vec![uploaded.file.id.clone()];
    assert_eq!(
        super::service::freeze(&db, &root, &blobs, &principal, &selected, true)
            .await
            .unwrap(),
        [uploaded.clone()]
    );
    selected.attachment_ids = vec![damaged.file.id];
    assert!(matches!(
        super::service::freeze(&db, &root, &blobs, &principal, &selected, true)
            .await
            .unwrap_err()
            .downcast_ref::<Failure>(),
        Some(Failure::Invalid)
    ));
    let mut gif = Vec::new();
    image::codecs::gif::GifEncoder::new(&mut gif)
        .encode_frames([
            image::Frame::new(image::RgbaImage::from_pixel(
                8,
                8,
                image::Rgba([255, 0, 0, 255]),
            )),
            image::Frame::new(image::RgbaImage::from_pixel(
                8,
                8,
                image::Rgba([0, 0, 255, 255]),
            )),
        ])
        .unwrap();
    for (bytes, valid) in [(&gif[..], true), (&gif[..gif.len() - 5], false)] {
        // Both inputs have a decodable first frame; only one animation is intact.
        assert!(image::load_from_memory_with_format(bytes, image::ImageFormat::Gif).is_ok());
        let animated = upload(
            &db,
            &root,
            &blobs,
            &principal,
            kanto_contracts::attachments::UploadAttachment {
                name: "image.gif".into(),
                content_type: "image/gif".into(),
                ..image_upload(bytes)
            },
        )
        .await
        .unwrap();
        selected.attachment_ids = vec![animated.file.id];
        assert_eq!(
            super::service::freeze(&db, &root, &blobs, &principal, &selected, true)
                .await
                .is_ok(),
            valid
        );
    }
    sqlx::query("insert into messages(chat_id,role,content,attachments_json) values($1,'user','old image',$2)")
        .bind(chat).bind(serde_json::to_string(&vec![uploaded.file.clone()]).unwrap()).execute(db.sqlite_pool().unwrap()).await.unwrap();
    let mut request: crate::runs::context::AdmittedRunRequest = serde_json::from_value(
        serde_json::json!({"prompt":"next", "execution_principal":"owner", "workspace_id":"proj", "chat_id":chat, "instructions":"Rules"})
    ).unwrap();
    assert_eq!(
        super::service::freeze(&db, &root, &blobs, &principal, &request, true)
            .await
            .unwrap()
            .len(),
        1
    );
    let mut checkpoint = serde_json::json!({"version":1, "mode":"harness",
        "baseline":{"version":1,"instructions":"Rules","context":""},
        "messages":[ChatMessage::text(ChatRole::User, "Text-only summary")]});
    let row = sqlx::query("insert into messages(chat_id,role,content,provider_payload_json) values($1,'runtime_compaction','',$2)")
        .bind(chat).bind(checkpoint.to_string()).execute(db.sqlite_pool().unwrap()).await.unwrap().last_insert_rowid();
    assert!(
        super::service::freeze(&db, &root, &blobs, &principal, &request, true)
            .await
            .unwrap()
            .is_empty()
    );
    let mut retained = ChatMessage::text(ChatRole::User, "Retained image");
    retained.content_parts = vec![
        ChatContentPart::ImageUrl {
            url: format!("attachment://{}", uploaded.file.id),
        };
        20
    ];
    checkpoint["messages"] = serde_json::json!([retained]);
    sqlx::query("update messages set provider_payload_json=$2 where id=$1")
        .bind(row)
        .bind(checkpoint.to_string())
        .execute(db.sqlite_pool().unwrap())
        .await
        .unwrap();
    assert_eq!(
        super::service::freeze(&db, &root, &blobs, &principal, &request, true)
            .await
            .unwrap()[0]
            .file
            .id,
        uploaded.file.id
    );
    let mut configuration = crate::storage::db::queries::configuration::load_configuration(&db)
        .await
        .unwrap();
    configuration.preferences.model_rules.all.compaction =
        Some(kanto_contracts::configuration::CompactionMode::Provider);
    request.configuration = Some(Box::new(configuration));
    checkpoint["mode"] = serde_json::json!("native");
    checkpoint["messages"] = serde_json::json!([]);
    sqlx::query(
        "insert into messages(chat_id,role,content,provider_payload_json)
         values($1,'runtime_compaction','',$2),($1,'runtime_context','',$3)",
    )
    .bind(chat)
    .bind(checkpoint.to_string())
    .bind(checkpoint["baseline"].to_string())
    .execute(db.sqlite_pool().unwrap())
    .await
    .unwrap();
    request.attachments = super::service::freeze(&db, &root, &blobs, &principal, &request, true)
        .await
        .unwrap();
    assert_eq!(request.attachments.len(), 1, "freeze the fallback image");
    assert!(
        super::service::freeze(&db, &root, &blobs, &principal, &request, false)
            .await
            .unwrap()
            .is_empty(),
        "fresh retry does not freeze history"
    );
    let (messages, _) = crate::runs::context::harness_transcript(&db, &root, &blobs, &request)
        .await
        .unwrap();
    assert_eq!(
        messages
            .iter()
            .flat_map(|message| &message.content_parts)
            .filter(|part| matches!(part, ChatContentPart::Image { .. }))
            .count(),
        16
    );
    let rows = crate::storage::db::queries::conversations::load_chat(&db, chat)
        .await
        .unwrap();
    assert_eq!(rows.len(), 4);
    let retained: serde_json::Value =
        serde_json::from_str(rows[1].provider_payload_json.as_deref().unwrap()).unwrap();
    assert_eq!(
        retained["messages"][0]["content_parts"]
            .as_array()
            .unwrap()
            .len(),
        20
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn historical_attachments_keep_their_original_scope_after_a_project_change() {
    use super::service;
    let db = database().await;
    crate::storage::db::migrations::canonical::migrate(&db)
        .await
        .unwrap();
    crate::storage::db::test_support::seed_user(&db, "owner").await;
    for project in ["scratch", "project-a", "project-b"] {
        sqlx::query("insert into workspaces(id,principal_id,label,path,device,inode) values($1,'owner',$1,$1,'1','1')")
            .bind(project).execute(db.sqlite_pool().unwrap()).await.unwrap();
    }
    let root = std::env::temp_dir().join(format!("kanto-attachment-move-{}", uuid::Uuid::new_v4()));
    let blobs = super::blob_store::BlobStore::new(root.join("blobs")).unwrap();
    let principal = Principal::verified("owner".into(), "admin".into());
    for source in ["scratch", "project-a"] {
        let uploaded = upload(
            &db,
            &root,
            &blobs,
            &principal,
            kanto_contracts::attachments::UploadAttachment {
                project_directory_id: source.into(),
                chat_id: None,
                name: "note.txt".into(),
                content_type: "text/plain".into(),
                data_base64: "Ym9keQ==".into(),
            },
        )
        .await
        .unwrap();
        let id = uploaded.file.id.clone();
        let chat =
            sqlx::query_scalar::<_, i64>("insert into chats(title) values('history') returning id")
                .fetch_one(db.sqlite_pool().unwrap())
                .await
                .unwrap();
        let message = crate::conversations::StoredMessage {
            steered: false,
            bot_id: None,
            id: 0,
            chat_id: chat,
            role: "user".into(),
            content: "file".into(),
            attachments: vec![uploaded.file],
            tool_name: None,
            tool_title: None,
            tool_target: None,
            tool_success: None,
            tool_presentation_json: None,
            provider_payload_json: None,
        };
        crate::storage::db::queries::conversations::save_message(&db, &message)
            .await
            .unwrap();
        let mut request: crate::runs::context::AdmittedRunRequest = serde_json::from_value(
            serde_json::json!({"prompt":"next", "execution_principal":"owner", "workspace_id":"project-b", "chat_id":chat})
        ).unwrap();
        request.attachments = service::freeze(&db, &root, &blobs, &principal, &request, true)
            .await
            .unwrap();
        assert_eq!(request.attachments[0].project_directory_id, source);
        assert_eq!(
            service::run_bytes(&db, &root, &blobs, &request, &id)
                .await
                .unwrap(),
            b"body"
        );
        request.attachment_ids = vec![id];
        assert!(
            service::freeze(&db, &root, &blobs, &principal, &request, true)
                .await
                .is_err()
        );
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn copying_again_restores_a_retired_destination_without_duplicates() {
    use crate::{
        identity::caller::test_support::caller,
        projects::Projects,
        resources::RuntimeResources,
        storage::{db::test_support::Fixture, installed::DurableStore},
    };

    let fixture = Fixture::sqlite().await;
    let db = &fixture.database;
    crate::storage::db::test_support::seed_user(db, "owner").await;
    let store = DurableStore::from_test_database(db.clone(), fixture.root.clone());
    let resources = RuntimeResources::from_store(store, &fixture.root).unwrap();
    let caller = caller(&resources, "owner").await.unwrap();
    let projects = Projects::new(db.clone());
    let source = fixture.root.join("source");
    let target = fixture.root.join("target");
    std::fs::create_dir(&source).unwrap();
    std::fs::create_dir(&target).unwrap();
    let source_directory_id = projects
        .register(caller.principal(), source.to_str().unwrap())
        .await
        .unwrap()
        .id;
    let target_directory_id = projects
        .register(caller.principal(), target.to_str().unwrap())
        .await
        .unwrap()
        .id;
    store_inline(db, "att_source", &source_directory_id).await;
    let request = kanto_contracts::attachments::CopyAttachment {
        id: "att_source".into(),
        source_directory_id,
        target_directory_id: target_directory_id.clone(),
    };
    let saved = super::service::copy(&resources, &caller, request.clone())
        .await
        .unwrap();
    assert_eq!(
        super::service::copy(&resources, &caller, request.clone())
            .await
            .unwrap(),
        saved
    );
    super::service::retire(&caller, &target_directory_id, &saved.file.id)
        .await
        .unwrap();
    assert_eq!(
        super::service::copy(&resources, &caller, request)
            .await
            .unwrap(),
        saved
    );
    assert_eq!(
        list_scoped_attachment_page(db, "owner", &target_directory_id, None)
            .await
            .unwrap(),
        [saved]
    );
}

async fn database() -> Database {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    {
        let pool = database.sqlite_pool().expect("sqlite fixture");
        sqlx::query(
            "create table if not exists canonical_schema_migrations(version integer primary key,name text not null,applied_at integer not null)",
        )
        .execute(pool)
        .await
        .unwrap();
    }
    database
}

fn attachment(id: &str, project: &str) -> Attachment {
    Attachment {
        file: StoredAttachment {
            id: id.into(),
            name: "note.txt".into(),
            content_type: "text/plain".into(),
            size: 4,
        },
        project_directory_id: project.into(),
        chat_id: None,
        sha256: "ab".repeat(32),
        retired: false,
    }
}

/// Commits one scope the way publication does: metadata and scope in one transaction.
async fn insert_scoped(
    database: &Database,
    principal: &str,
    attachment: &Attachment,
    blob: BlobPointer<'_>,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    insert_scoped_attachment_in(&mut tx, principal, attachment, blob, None).await?;
    tx.commit().await
}

async fn store_inline(database: &Database, id: &str, project: &str) {
    insert_scoped(
        database,
        "owner",
        &attachment(id, project),
        BlobPointer {
            backend_id: "",
            object_key: "",
            stored_size: 0,
        },
    )
    .await
    .unwrap();
    seed_attachment(
        database,
        id,
        "note.txt",
        "text/plain",
        4,
        b"body",
        "",
        "",
        0,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn migrations_create_both_tables_once() {
    let database = database().await;
    migrate_attachments(&database).await.unwrap();
    migrate_attachments(&database).await.unwrap();
    migrate_attachment_scopes(&database).await.unwrap();
    let pool = database.sqlite_pool().expect("sqlite fixture");
    let versions: Vec<(i64,)> =
        sqlx::query_as("select version from canonical_schema_migrations where version=5")
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(versions.len(), 1);
    let tables: Vec<(String,)> = sqlx::query_as(
        "select name from sqlite_master where type='table' and name in ('attachments','attachment_scopes') order by name",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(
        tables.into_iter().map(|row| row.0).collect::<Vec<_>>(),
        ["attachment_scopes", "attachments"]
    );
}

#[tokio::test]
async fn scoped_attachment_is_principal_and_project_bound() {
    let database = database().await;
    migrate_attachments(&database).await.unwrap();
    migrate_attachment_scopes(&database).await.unwrap();
    store_inline(&database, "att_one", "proj").await;
    let stored = scoped_attachment(&database, "owner", "proj", "att_one")
        .await
        .unwrap();
    assert_eq!(stored.file.id, "att_one");
    assert_eq!(stored.project_directory_id, "proj");
    let other_principal = scoped_attachment(&database, "intruder", "proj", "att_one")
        .await
        .unwrap_err();
    assert!(other_principal.downcast_ref::<Failure>().is_some());
    let other_project = scoped_attachment(&database, "owner", "elsewhere", "att_one")
        .await
        .unwrap_err();
    assert!(other_project.downcast_ref::<Failure>().is_some());
}

#[tokio::test]
async fn claiming_a_saved_upload_keeps_its_identity_and_checks_custody() {
    let db = database().await;
    crate::storage::db::migrations::canonical::migrate(&db)
        .await
        .unwrap();
    for (user, directory) in [("owner", "proj"), ("intruder", "other")] {
        crate::storage::db::test_support::seed_user(&db, user).await;
        sqlx::query("insert into workspaces(id,principal_id,label,path,device,inode) values($1,$2,$1,$1,'1','1')")
            .bind(directory)
            .bind(user)
            .execute(db.sqlite_pool().expect("sqlite fixture"))
            .await
            .unwrap();
    }
    let id = format!("att_{}", "12".repeat(16));
    store_inline(&db, &id, "proj").await;
    let owner = Principal::verified("owner".into(), "admin".into());
    let intruder = Principal::verified("intruder".into(), "admin".into());
    let claim = super::service::claim;
    assert_eq!(
        claim(&db, &owner, "proj", &id).await.unwrap(),
        attachment(&id, "proj")
    );
    assert!(matches!(
        claim(&db, &intruder, "other", &id)
            .await
            .unwrap_err()
            .downcast_ref::<Failure>(),
        Some(Failure::Forbidden)
    ));
    retire_scoped_attachment(&db, owner.user_id(), "proj", &id)
        .await
        .unwrap();
    assert!(matches!(
        claim(&db, &owner, "proj", &id)
            .await
            .unwrap_err()
            .downcast_ref::<Failure>(),
        Some(Failure::Forbidden)
    ));
}

#[tokio::test]
async fn retirement_leaves_the_row_but_hides_it_from_listing() {
    use kanto_contracts::events::{AppEvent, ChangeDomain};
    let database = database().await;
    migrate_attachments(&database).await.unwrap();
    migrate_attachment_scopes(&database).await.unwrap();
    store_inline(&database, "att_one", "proj").await;
    store_inline(&database, "att_two", "proj").await;
    assert_eq!(
        list_scoped_attachment_page(&database, "owner", "proj", None)
            .await
            .unwrap()
            .len(),
        2
    );
    let mut events = database.signals().subscribe();
    for _ in 0..2 {
        retire_scoped_attachment(&database, "owner", "proj", "att_one")
            .await
            .unwrap();
    }
    let changed = events.try_recv().unwrap();
    assert_eq!(changed.principal, "owner");
    assert_eq!(
        changed.event,
        AppEvent::DataChanged {
            domain: ChangeDomain::SavedFiles
        }
    );
    let listed = list_scoped_attachment_page(&database, "owner", "proj", None)
        .await
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].file.id, "att_two");
    // The recorded retirement survives; only listing filters it.
    assert!(
        scoped_attachment(&database, "owner", "proj", "att_one")
            .await
            .unwrap()
            .retired
    );
    assert!(
        retire_scoped_attachment(&database, "intruder", "proj", "att_two")
            .await
            .unwrap_err()
            .downcast_ref::<Failure>()
            .is_some()
    );
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn scoped_inline_payload_with_empty_key_is_readable() {
    let db = database().await;
    crate::storage::db::migrations::canonical::migrate(&db)
        .await
        .unwrap();
    crate::storage::db::test_support::seed_user(&db, "owner").await;
    sqlx::query("insert into workspaces(id,principal_id,label,path,device,inode) values('proj','owner','proj','proj','1','1')")
        .execute(db.sqlite_pool().unwrap()).await.unwrap();
    let bytes = b"legacy body";
    let hash = data_encoding::HEXLOWER.encode(&sha2::Sha256::digest(bytes));
    let id = format!("att_{hash}");
    let compressed = zstd::stream::encode_all(&bytes[..], 3).unwrap();
    seed_attachment(
        &db,
        &id,
        "legacy.txt",
        "text/plain",
        bytes.len() as i64,
        &compressed,
        "embedded",
        "",
        compressed.len() as i64,
    )
    .await
    .unwrap();
    let root = std::env::temp_dir().join(format!("kanto-legacy-inline-{}", uuid::Uuid::new_v4()));
    let blobs = super::blob_store::BlobStore::new(root.join("blobs")).unwrap();
    let principal = Principal::verified("owner".into(), "admin".into());
    sqlx::query("insert into attachment_scopes(id,principal_id,workspace_id,sha256) values($1,'owner','proj',$2)")
        .bind(&id)
        .bind(&hash)
        .execute(db.sqlite_pool().unwrap())
        .await
        .unwrap();
    let (total, chunk) = super::service::read_bytes(&db, &root, &blobs, &principal, "proj", &id, 0)
        .await
        .unwrap();
    assert_eq!(total, bytes.len() as u64);
    assert_eq!(chunk.as_slice(), bytes);
    // External-backend rows must not be reinterpreted as local inline bytes.
    seed_attachment(
        &db,
        &id,
        "legacy.txt",
        "text/plain",
        bytes.len() as i64,
        &compressed,
        "s3",
        "",
        compressed.len() as i64,
    )
    .await
    .unwrap();
    assert!(
        super::service::read_bytes(&db, &root, &blobs, &principal, "proj", &id, 0)
            .await
            .is_err()
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn metadata_and_scope_roll_back_together() {
    let database = database().await;
    migrate_attachments(&database).await.unwrap();
    migrate_attachment_scopes(&database).await.unwrap();
    let pool = database.sqlite_pool().expect("sqlite fixture");
    sqlx::query(
        "create trigger fail_scope before insert on attachment_scopes begin select raise(abort,'fixture'); end",
    )
    .execute(pool)
    .await
    .unwrap();
    let result = insert_scoped(
        &database,
        "owner",
        &attachment("att_fail", "proj"),
        BlobPointer {
            backend_id: "",
            object_key: "",
            stored_size: 0,
        },
    )
    .await;
    assert!(result.is_err());
    let metadata: i64 = sqlx::query_scalar("select count(*) from attachments where id='att_fail'")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(
        metadata, 0,
        "metadata must not survive a failed scope insert"
    );
    let scopes: i64 =
        sqlx::query_scalar("select count(*) from attachment_scopes where id='att_fail'")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(scopes, 0);
}

/// The publication writer checks both the project grant and the enabled admin role
/// after staging, before any attachment metadata can be inserted.
#[tokio::test]
async fn publication_refuses_a_grant_withdrawn_after_staging() {
    let database = database().await;
    migrate_attachments(&database).await.unwrap();
    migrate_attachment_scopes(&database).await.unwrap();
    let pool = database.sqlite_pool().expect("sqlite fixture");
    sqlx::query(
        "create table users(id text primary key, role text not null, enabled boolean not null)",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("create table workspaces(id text primary key, principal_id text not null)")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("insert into users values('owner','admin',1)")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("insert into workspaces values('proj','owner')")
        .execute(pool)
        .await
        .unwrap();
    let staged = |id: &str| Prepared {
        attachment: attachment(id, "proj"),
        location: BlobLocation {
            backend_id: String::new(),
            object_key: String::new(),
            stored_size: 0,
        },
    };
    let principal = Principal::verified("owner".into(), "admin".into());
    publish_prepared(&database, &principal, staged("att_ok"), None)
        .await
        .expect("the admin grant publishes");
    sqlx::query("delete from workspaces where id='proj'")
        .execute(pool)
        .await
        .unwrap();
    assert!(
        publish_prepared(&database, &principal, staged("att_without_project"), None)
            .await
            .is_err()
    );
    sqlx::query("insert into workspaces values('proj','owner')")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("update users set role='user' where id='owner'")
        .execute(pool)
        .await
        .unwrap();
    assert!(
        publish_prepared(&database, &principal, staged("att_late"), None)
            .await
            .is_err()
    );
    let published: i64 = sqlx::query_scalar(
        "select count(*) from attachments where id in ('att_late','att_without_project')",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(
        published, 0,
        "a grant withdrawn after staging publishes nothing"
    );
}

#[tokio::test]
async fn payload_metadata_round_trip() {
    let database = database().await;
    migrate_attachments(&database).await.unwrap();
    seed_attachment(
        &database,
        "att_payload",
        "proof.bin",
        "application/octet-stream",
        4,
        &[0, 1, 2, 255],
        "embedded",
        "objects/proof",
        4,
    )
    .await
    .unwrap();
    let (name, content_type, size, inline, key, backend_id) =
        attachment_payload_metadata(&database, "att_payload", 4)
            .await
            .unwrap()
            .unwrap();
    assert_eq!(
        (name.as_str(), content_type.as_str(), size),
        ("proof.bin", "application/octet-stream", 4)
    );
    assert_eq!(inline, Some(vec![0, 1, 2, 255]));
    assert_eq!(key.as_deref(), Some("objects/proof"));
    assert_eq!(backend_id, "embedded");
    assert!(attachment_payload_metadata(&database, "att_payload", 3)
        .await
        .unwrap()
        .unwrap()
        .3
        .is_none());
    assert!(attachment_payload_metadata(&database, "missing", 4)
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn gallery_paginates_beyond_256_without_losing_scope_or_a_deleted_cursor() {
    let database = database().await;
    migrate_attachments(&database).await.unwrap();
    migrate_attachment_scopes(&database).await.unwrap();
    for i in 0..260 {
        store_inline(&database, &format!("att_{i:04}"), "proj").await;
    }
    store_inline(&database, "att_elsewhere", "other").await;
    sqlx::query(
        "update attachment_scopes set created_at='2026-11-20 00:00:00' where workspace_id='proj'",
    )
    .execute(database.sqlite_pool().unwrap())
    .await
    .unwrap();
    sqlx::query(
        "update attachment_scopes set created_at='2026-11-21 00:00:00' where id='att_0000'",
    )
    .execute(database.sqlite_pool().unwrap())
    .await
    .unwrap();
    let first = list_scoped_attachment_page(&database, "owner", "proj", None)
        .await
        .unwrap();
    assert_eq!(first.len(), 256);
    for (index, listed) in first.iter().enumerate() {
        let expected = if index == 0 { 0 } else { 260 - index };
        assert_eq!(listed.file.id, format!("att_{expected:04}"));
        assert_eq!(
            *listed,
            scoped_attachment(&database, "owner", "proj", &listed.file.id)
                .await
                .unwrap()
        );
    }
    let cursor = &first.last().unwrap().file.id;
    retire_scoped_attachment(&database, "owner", "proj", cursor)
        .await
        .unwrap();
    let next = list_scoped_attachment_page(&database, "owner", "proj", Some(cursor))
        .await
        .unwrap();
    assert_eq!(next.len(), 4);
    assert!(next
        .iter()
        .all(|a| a.file.id < *cursor && a.project_directory_id == "proj"));
    assert!(
        list_scoped_attachment_page(&database, "intruder", "proj", None)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(list_scoped_attachment_page(
        &database,
        "owner",
        "proj",
        Some(&next.last().unwrap().file.id)
    )
    .await
    .unwrap()
    .is_empty());
}

#[tokio::test]
async fn text_only_continuation_authorizes_archived_metadata_without_opening_blobs() {
    let db = database().await;
    crate::storage::db::migrations::canonical::migrate(&db)
        .await
        .unwrap();
    crate::storage::db::test_support::seed_user(&db, "owner").await;
    sqlx::query("insert into workspaces(id,principal_id,label,path,device,inode) values('proj','owner','Project','/unused','1','1')")
        .execute(db.sqlite_pool().unwrap()).await.unwrap();
    let chat = crate::conversations::service::create_chat(&db, "Archive")
        .await
        .unwrap();
    let mut files = Vec::new();
    for index in 0..(super::service::PROMPT_ATTACHMENTS + 5) {
        let id = format!("att_archive_{index}");
        store_inline(&db, &id, "proj").await;
        if index >= 5 {
            retire_scoped_attachment(&db, "owner", "proj", &id)
                .await
                .unwrap();
        }
        // Metadata is authorized, but these deliberately invalid payload bytes
        // cannot be decoded. Historical inputs are validated on actual reads.
        files.push(attachment(&id, "proj").file);
    }
    sqlx::query("insert into messages(chat_id,role,content,attachments_json) values($1,'user','archived',$2)")
        .bind(chat)
        .bind(serde_json::to_string(&files).unwrap())
        .execute(db.sqlite_pool().unwrap())
        .await
        .unwrap();
    let root =
        std::env::temp_dir().join(format!("kanto-archive-metadata-{}", uuid::Uuid::new_v4()));
    let blobs = super::blob_store::BlobStore::new(root.join("blobs")).unwrap();
    let principal = Principal::verified("owner".into(), "admin".into());
    let mut request: crate::runs::context::AdmittedRunRequest = serde_json::from_value(
        serde_json::json!({"prompt":"next", "execution_principal":"owner", "workspace_id":"proj", "chat_id":chat})
    ).unwrap();
    request.attachments = super::service::freeze(&db, &root, &blobs, &principal, &request, true)
        .await
        .unwrap();
    assert_eq!(request.attachments.len(), 5);
    assert!(
        super::service::run_bytes(&db, &root, &blobs, &request, "att_archive_0")
            .await
            .is_err()
    );
    request.attachment_ids = vec!["att_archive_0".into()];
    assert!(
        super::service::freeze(&db, &root, &blobs, &principal, &request, true)
            .await
            .is_err()
    );
    std::fs::remove_dir_all(root).unwrap();
}

/// The image budget is spent oldest first. Once the chat has used it up, a new
/// image gets the placeholder; the earlier images keep their places, so the
/// rebuilt history still starts with the previous request.
#[tokio::test]
async fn a_new_image_over_budget_gets_the_placeholder_and_old_ones_stay() {
    use kanto_contracts::providers::wire::{ChatContentPart, ChatMessage, ChatRole};
    let db = database().await;
    crate::storage::db::migrations::canonical::migrate(&db)
        .await
        .unwrap();
    crate::storage::db::test_support::seed_user(&db, "owner").await;
    sqlx::query("insert into workspaces(id,principal_id,label,path,device,inode) values('proj','owner','proj','proj','1','1')")
        .execute(db.sqlite_pool().unwrap()).await.unwrap();
    let chat = crate::storage::db::queries::conversations::create_chat(&db, "budget")
        .await
        .unwrap();
    let root = std::env::temp_dir().join(format!("kanto-image-budget-{}", uuid::Uuid::new_v4()));
    let blobs = super::blob_store::BlobStore::new(root.join("blobs")).unwrap();
    let principal = Principal::verified("owner".into(), "admin".into());
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(1, 1)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    use base64::Engine as _;
    let uploaded = upload(
        &db,
        &root,
        &blobs,
        &principal,
        kanto_contracts::attachments::UploadAttachment {
            project_directory_id: "proj".into(),
            chat_id: Some(chat),
            name: "image.png".into(),
            content_type: "image/png".into(),
            data_base64: base64::engine::general_purpose::STANDARD.encode(png.into_inner()),
        },
    )
    .await
    .unwrap();
    let images = |count: usize, text: &str| {
        let mut message = ChatMessage::text(ChatRole::User, text);
        message.injected = true;
        message.content_parts = vec![
            ChatContentPart::ImageUrl {
                url: format!("attachment://{}", uploaded.file.id),
            };
            count
        ];
        serde_json::to_string(&message).unwrap()
    };
    let save = |payload: String| {
        let db = db.clone();
        async move {
            sqlx::query("insert into messages(chat_id,role,content,provider_payload_json) values($1,'provider_context','',$2)")
                .bind(chat).bind(payload).execute(db.sqlite_pool().unwrap()).await.unwrap();
        }
    };
    let mut request: crate::runs::context::AdmittedRunRequest = serde_json::from_value(
        serde_json::json!({"prompt":"next", "execution_principal":"owner", "workspace_id":"proj", "chat_id":chat, "instructions":"Rules"}),
    )
    .unwrap();
    let assemble = |request: &crate::runs::context::AdmittedRunRequest| {
        let (db, root, blobs, request) = (db.clone(), root.clone(), blobs.clone(), request.clone());
        async move {
            crate::runs::context::transcript(&db, &root, &blobs, &request, String::new())
                .await
                .unwrap()
                .0
        }
    };
    let count = |messages: &[ChatMessage], image: bool| {
        messages
            .iter()
            .flat_map(|message| &message.content_parts)
            .filter(|part| match part {
                ChatContentPart::Image { .. } => image,
                ChatContentPart::Text { text } => {
                    !image && text == crate::runs::context::IMAGE_OMITTED
                }
                _ => false,
            })
            .count()
    };

    save(images(16, "Sixteen images")).await;
    request.attachments = super::service::freeze(&db, &root, &blobs, &principal, &request, true)
        .await
        .unwrap();
    let first = assemble(&request).await;
    assert_eq!(count(&first, true), 16);
    assert_eq!(count(&first, false), 0);

    save(images(1, "One more image")).await;
    request.attachments = super::service::freeze(&db, &root, &blobs, &principal, &request, true)
        .await
        .unwrap();
    let next = assemble(&request).await;
    assert_eq!(
        &next[..first.len()],
        &first[..],
        "earlier messages keep their images"
    );
    assert_eq!(count(&next, true), 16);
    assert_eq!(count(&next, false), 1, "the new image gets the placeholder");
    std::fs::remove_dir_all(root).unwrap();
}
