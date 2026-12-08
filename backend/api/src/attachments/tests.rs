use super::*;
mod media;
mod probe;
mod transfers;
use transfers::check_transfers;
#[test]
fn attachments_in_owned_process() {
    if std::env::var_os("KANTO_ATTACHMENT_FIXTURE").is_some() {
        tokio::runtime::Runtime::new().unwrap().block_on(check());
        println!("owned attachment fixture completed");
        return;
    }
    let directory = crate::test_directory::TestDirectory::new("kanto-attachments");
    let root = directory.to_path_buf();
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("KANTO_") {
            command.env_remove(key);
        }
    }
    let result = command
        .args([
            "--exact",
            "attachments::tests::attachments_in_owned_process",
            "--nocapture",
        ])
        .env("KANTO_ATTACHMENT_FIXTURE", "1")
        .env("HOME", &root)
        .env("KANTO_DATA_DIR", &root)
        .env("XDG_DATA_HOME", &root)
        .env("XDG_CONFIG_HOME", &root)
        .env("XDG_CACHE_HOME", &root)
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(
        result.status.success()
            && String::from_utf8_lossy(&result.stdout)
                .contains("owned attachment fixture completed"),
        "Owned attachment fixture failed:\n{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}
async fn check() {
    use crate::{auth::http::HttpState, host, resources::RuntimeResourceScope};
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use kanto_client::{
        attachments::AttachmentConnection, connection::ClientError, projects::ProjectConnection,
    };
    use kanto_runtime::storage::installed::DurableStore;
    let root = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    let store = DurableStore::connect("sqlite::memory:").await.unwrap();
    let resources =
        crate::resources::RuntimeResources::from_store(store.clone(), &root.join("installation"))
            .unwrap();
    let hash = store
        .identity()
        .hash_password("owned attachment password")
        .await
        .unwrap();
    store
        .identity()
        .create_initial_admin("a", "a", &hash, 1)
        .await
        .unwrap();
    let pool = store.database.sqlite_pool().expect("SQLite");
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('b','b','admin',true,1,1)").execute(pool).await.unwrap();
    let now = kanto_runtime::storage::unix_timestamp().unwrap() as i64;
    let sa = store.identity().issue_session("a", now).await.unwrap();
    let sb = store.identity().issue_session("b", now).await.unwrap();
    let pa = store
        .identity()
        .authenticate(&sa.token, now)
        .await
        .unwrap()
        .unwrap();
    let pb = store
        .identity()
        .authenticate(&sb.token, now)
        .await
        .unwrap()
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let security = HttpState::new(&store, root.join("installation"), &origin).unwrap();
    let runtime = security.runtime_id.clone();
    let router = host::router(host::headless_frontend(), resources.clone(), security);
    let server =
        tokio::spawn(async move { dioxus::server::axum::serve(listener, router).await.unwrap() });
    let a = probe::FixtureConnection::new(&origin, &sa.token);
    let b = probe::FixtureConnection::new(&origin, &sb.token);
    std::fs::create_dir(root.join("a")).unwrap();
    std::fs::create_dir(root.join("b")).unwrap();
    std::fs::create_dir(root.join("a-other")).unwrap();
    let wa = a
        .register_project(root.join("a").to_str().unwrap().into())
        .await
        .unwrap();
    let wa_other = a
        .register_project(root.join("a-other").to_str().unwrap().into())
        .await
        .unwrap();
    let wb = b
        .register_project(root.join("b").to_str().unwrap().into())
        .await
        .unwrap();
    let request = |project_directory: String, name: &str| UploadAttachment {
        project_directory_id: project_directory,
        chat_id: None,
        name: name.into(),
        content_type: "text/plain".into(),
        data_base64: STANDARD.encode(b"private fixture text"),
    };
    let aa = a
        .upload_attachment(request(wa.id.clone(), "../../alpha.txt"))
        .await
        .unwrap();
    let bb = b
        .upload_attachment(request(wb.id.clone(), "beta.txt"))
        .await
        .unwrap();
    assert_ne!(aa.file.id, bb.file.id);
    assert_eq!(aa.sha256, bb.sha256);
    assert_eq!(aa.file.name, "alpha.txt");
    assert_eq!(
        a.attachments(wa.id.clone()).await.unwrap(),
        vec![aa.clone()]
    );
    assert!(matches!(
        b.attachment_chunk(wa.id.clone(), aa.file.id.clone(), 0)
            .await,
        Err(ClientError::Forbidden)
    ));
    assert!(matches!(
        b.attachment_chunk(wb.id.clone(), aa.file.id.clone(), 0)
            .await,
        Err(ClientError::Forbidden)
    ));
    assert!(matches!(
        b.retire_attachment(wb.id.clone(), aa.file.id.clone()).await,
        Err(ClientError::Forbidden)
    ));
    assert_eq!(
        a.attachment_directory(aa.file.id.clone()).await.unwrap(),
        wa.id
    );
    assert_eq!(
        b.attachment_directory(aa.file.id.clone()).await,
        Err(ClientError::Forbidden)
    );
    assert_eq!(
        a.claim_attachment(wa.id.clone(), aa.file.id.clone())
            .await
            .unwrap(),
        aa
    );
    assert!(matches!(
        b.claim_attachment(wb.id.clone(), aa.file.id.clone()).await,
        Err(ClientError::Forbidden)
    ));
    let chunk = a
        .attachment_chunk(wa.id.clone(), aa.file.id.clone(), 0)
        .await
        .unwrap();
    assert_eq!(chunk.bytes, b"private fixture text");
    let mut run: crate::agent_runtime::AdmittedRunRequest = serde_json::from_value(serde_json::json!({"prompt":"fixture","execution_principal":"a","workspace_id":wa.id,"attachment_ids":[aa.file.id]})).unwrap();
    run.install_authorized_attachments(
        resources
            .scope(kanto_runtime::attachments::service::freeze(
                &resources.store.database,
                &resources.data_dir,
                &resources.handles.blobs,
                &pa,
                &run,
                true,
            ))
            .await
            .unwrap(),
    );
    let forged = fixture_forged_context(&run, Some(wb.id.clone()), Some("b".into()));
    assert!(resources
        .scope(kanto_runtime::attachments::service::freeze(
            &resources.store.database,
            &resources.data_dir,
            &resources.handles.blobs,
            &pb,
            &forged,
            true,
        ))
        .await
        .is_err());
    assert!(resources
        .scope(kanto_runtime::attachments::service::run_bytes(
            &resources.store.database,
            &resources.data_dir,
            &resources.handles.blobs,
            &forged,
            &aa.file.id
        ))
        .await
        .is_err());
    a.retire_attachment(wa.id.clone(), aa.file.id.clone())
        .await
        .unwrap();
    assert!(matches!(
        a.claim_attachment(wa.id.clone(), aa.file.id.clone()).await,
        Err(ClientError::Forbidden)
    ));
    assert!(matches!(
        a.attachment_chunk(wa.id.clone(), aa.file.id.clone(), 0)
            .await,
        Err(ClientError::Forbidden)
    ));
    assert!(resources
        .scope(kanto_runtime::attachments::service::freeze(
            &resources.store.database,
            &resources.data_dir,
            &resources.handles.blobs,
            &pa,
            &run,
            true,
        ))
        .await
        .is_err());
    assert_eq!(
        resources
            .scope(kanto_runtime::attachments::service::run_bytes(
                &resources.store.database,
                &resources.data_dir,
                &resources.handles.blobs,
                &run,
                &aa.file.id
            ))
            .await
            .unwrap(),
        b"private fixture text"
    );
    assert_eq!(
        b.attachment_chunk(wb.id.clone(), bb.file.id.clone(), 0)
            .await
            .unwrap()
            .total,
        20
    );
    // Owner+metadata publish atomically even if scope insertion fails.
    sqlx::query("create trigger fail_attachment before insert on attachment_scopes begin select raise(abort,'owned fixture'); end").execute(pool).await.unwrap();
    let before: i64 = sqlx::query_scalar("select count(*) from attachments")
        .fetch_one(pool)
        .await
        .unwrap();
    let failed = UploadAttachment {
        data_base64: STANDARD.encode(b"must not become a permanent object"),
        ..request(wa.id.clone(), "failed.txt")
    };
    let body = STANDARD.decode(&failed.data_base64).unwrap();
    use sha2::{Digest as _, Sha256};
    let hash = data_encoding::HEXLOWER.encode(&Sha256::digest(body));
    assert_eq!(
        a.upload_attachment(failed).await.unwrap_err(),
        ClientError::Rejected(507)
    );
    let key = format!("sha256/{}/{}/{hash}.zst", &hash[..2], &hash[2..4]);
    assert!(!resources.handles.blobs.root().join(key).exists());
    let after: i64 = sqlx::query_scalar("select count(*) from attachments")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(before, after);
    sqlx::query("drop trigger fail_attachment")
        .execute(pool)
        .await
        .unwrap();
    // A poisoned embedded object cannot escape through a symlink or decompressor.
    let (_, _, _, _, key, _) =
        kanto_runtime::storage::db::queries::attachments::attachment_payload_metadata(
            &store.database,
            &bb.file.id,
            0,
        )
        .await
        .unwrap()
        .unwrap();
    let path = resources.data_dir.join("blobs").join(key.unwrap());
    let backup = path.with_extension("preserved");
    std::fs::rename(&path, &backup).unwrap();
    let outside = root.join("not-a-blob.txt");
    std::fs::write(&outside, b"must not be exposed").unwrap();
    std::os::unix::fs::symlink(&outside, &path).unwrap();
    assert!(b
        .attachment_chunk(wb.id.clone(), bb.file.id.clone(), 0)
        .await
        .is_err());
    std::fs::rename(&path, path.with_extension("rejected-symlink")).unwrap();
    std::fs::rename(&backup, &path).unwrap();
    check_transfers(&a, &b, &wa.id, &wa_other.id, &wb.id, &resources, &pa).await;
    media::check_media(&a, &origin, &runtime, &sa.token, &sb.token, &wa.id).await;
    // Put a page of newer rows before beta. Its ID sorts below the first
    // page's cursor but is still the next entry in creation order.
    sqlx::query(
        "with recursive n(i) as (values(1) union all select i+1 from n where i<256)
         insert into attachments(id,name,content_type,original_size,compressed_data)
         select printf('page_%03d',i),'saved.txt','text/plain',0,x'' from n",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "insert into attachment_scopes(id,principal_id,workspace_id,sha256,created_at)
         select id,'b',$1,$2,'9999-01-01 00:00:00' from attachments where id glob 'page_*'",
    )
    .bind(&wb.id)
    .bind(&bb.sha256)
    .execute(pool)
    .await
    .unwrap();
    let all = b.attachments(wb.id.clone()).await.unwrap();
    assert_eq!(all.len(), 257);
    assert_eq!(all[255].file.id, "page_001");
    assert_eq!(all[256], bb);

    server.abort();
    let _ = server.await;
    println!(
        "Different-principal registered HTTP ownership, no content-hash identity collision, retirement/frozen manifest, atomic failure, and symlink denial checked. No inference; SQLite only."
    );
}

/// Test-only fixture shaping over the admitted snapshot. Fixtures serialize the
/// runtime type and change only intent/fixture fields; frozen-authority fields
/// still require explicit JSON and remain rejected by production paths.
pub(crate) fn fixture_attachment_selection(
    request: &kanto_runtime::runs::context::AdmittedRunRequest,
    ids: Vec<String>,
) -> kanto_runtime::runs::context::AdmittedRunRequest {
    let mut value = serde_json::to_value(request).unwrap();
    value["attachment_ids"] = serde_json::to_value(ids).unwrap();
    serde_json::from_value(value).unwrap()
}

pub(crate) fn fixture_forged_context(
    request: &kanto_runtime::runs::context::AdmittedRunRequest,
    project_directory_id: Option<String>,
    principal: Option<String>,
) -> kanto_runtime::runs::context::AdmittedRunRequest {
    let mut value = serde_json::to_value(request).unwrap();
    value["workspace_id"] = serde_json::to_value(project_directory_id).unwrap();
    value["execution_principal"] = serde_json::to_value(principal).unwrap();
    serde_json::from_value(value).unwrap()
}
