use super::*;
use crate::conversations::StoredMessage;
use crate::storage::db::queries::conversations as queries;
use kanto_contracts::tools::{ToolPresentation, ToolPresentationKind};
use sha2::{Digest, Sha256};

struct Fixture {
    owner: LanguageService,
    caller: LiveLanguageCaller,
    chat: i64,
}
impl Fixture {
    async fn new() -> Self {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::migrations::canonical::migrate(&db)
            .await
            .unwrap();
        let identity = IdentityService::new(db.clone());
        identity.migrate().await.unwrap();
        identity
            .create_initial_admin("owner", "owner", "unused fixture PHC", 1)
            .await
            .unwrap();
        let session = identity
            .issue_session("owner", auth_now().unwrap())
            .await
            .unwrap();
        let caller =
            LiveLanguageCaller::from_session("captured-runtime".into(), identity, session.token)
                .await
                .unwrap();
        let chat = queries::create_chat(&db, "Snapshots").await.unwrap();
        // A deliberately absent data directory: detached syntax must not need
        // a project root, active editor document or LSP registration.
        let absent =
            std::env::temp_dir().join(format!("kanto-captured-absent-{}", uuid::Uuid::new_v4()));
        let owner = LanguageService::new(
            "captured-runtime".into(),
            db,
            absent,
            RuntimeLifecycle::new_shared(),
        );
        Self {
            owner,
            caller,
            chat,
        }
    }
    async fn request(
        &self,
        path: &str,
        before: Option<&str>,
        after: &str,
        side: EvidenceSide,
    ) -> CapturedSyntaxRequest {
        let presentation = ToolPresentation {
            kind: ToolPresentationKind::Write,
            target: Some(path.into()),
            before: before.map(str::to_owned),
            after: Some(after.into()),
            ..Default::default()
        };
        let raw = serde_json::to_string(&presentation).unwrap();
        let id = queries::save_message(
            &self.owner.database,
            &StoredMessage {
                steered: false,
                bot_id: None,
                id: 0,
                chat_id: self.chat,
                role: "tool".into(),
                content: "Written".into(),
                tool_name: Some("write_file".into()),
                tool_title: Some("Write file".into()),
                tool_target: Some(path.into()),
                tool_success: Some(true),
                tool_presentation_json: Some(raw.clone()),
                provider_payload_json: None,
                attachments: vec![],
            },
        )
        .await
        .unwrap();
        let text = if side == EvidenceSide::Before {
            before.unwrap()
        } else {
            after
        };
        CapturedSyntaxRequest {
            runtime_id: self.owner.runtime_id.clone(),
            client_epoch: "captured-epoch".into(),
            evidence: CapturedEvidence {
                chat_id: self.chat,
                message_id: id,
                file: EvidenceFile::Presentation,
                side,
                presentation_revision: data_encoding::HEXLOWER
                    .encode(&Sha256::digest(raw.as_bytes())),
                source_digest: data_encoding::HEXLOWER.encode(&Sha256::digest(text.as_bytes())),
                source_bytes: text.len() as u32,
            },
            range: ByteRange {
                start: 0,
                end: text.len() as u32,
            },
        }
    }
}
#[tokio::test]
async fn actual_rust_and_typescript_captures_parse_stored_snapshots_not_todays_file() {
    let f = Fixture::new().await;
    let root = std::env::temp_dir().join(format!("kanto-captured-disk-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    for (name, before, after) in [
        (
            "main.rs",
            "fn old() { let s = \"before é🙂\"; }\n",
            "fn captured() { let s = \"after 中文🙂\"; }\n",
        ),
        (
            "main.ts",
            "const old: string = 'before é🙂';\n",
            "function captured(v: string): string { return 'after 中文🙂'; }\n",
        ),
        (
            "view.jsx",
            "const View = () => <div title='before é🙂' />;\n",
            "const View = () => <div title='after 中文🙂' />;\n",
        ),
        (
            "view.tsx",
            "const View = (v: string) => <div title='before é🙂' />;\n",
            "const View = (v: string) => <div title='after 中文🙂' />;\n",
        ),
    ] {
        let path = root.join(name);
        std::fs::write(&path, "CURRENT DISK IS NOT CAPTURED SOURCE\n").unwrap();
        for side in [EvidenceSide::Before, EvidenceSide::After] {
            let request = f
                .request(path.to_str().unwrap(), Some(before), after, side)
                .await;
            let result = f
                .owner
                .captured_syntax(&f.caller, request.clone())
                .await
                .unwrap();
            let text = if side == EvidenceSide::Before {
                before
            } else {
                after
            };
            assert_eq!(result.queried_text, text);
            assert_eq!(result.support, SyntaxSupport::TreeSitter);
            assert!(result.valid_for(&request));
            assert!(!result.highlights.is_empty());
            assert!(result
                .highlights
                .iter()
                .any(|s| s.capture.starts_with("string")
                    && text[s.range.start as usize..s.range.end as usize].contains("🙂")));
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                "CURRENT DISK IS NOT CAPTURED SOURCE\n"
            );
            std::fs::remove_file(&path).unwrap();
            let again = f.owner.captured_syntax(&f.caller, request).await.unwrap();
            assert_eq!(
                result, again,
                "no current-file substitution, even after deletion"
            );
            std::fs::write(&path, "CURRENT DISK IS NOT CAPTURED SOURCE\n").unwrap();
        }
    }
    assert!(!f.owner.data_dir.exists());
    assert!(
        f.owner.documents.lock().unwrap().is_empty(),
        "no editor/LSP documents repurposed"
    );
    assert_eq!(f.owner.servers.available_permits(), 8);
    f.owner.shutdown().await.unwrap();
    std::fs::remove_dir_all(root).unwrap();
}
#[tokio::test]
async fn captured_sources_use_every_supported_editor_language_extension() {
    let f = Fixture::new().await;
    for (extensions, language, text) in [
        (
            vec!["py", "pyi"],
            "python",
            "def captured():\n    return 'text'\n",
        ),
        (vec!["go"], "go", "package main\nvar text = \"text\"\n"),
        (vec!["c", "h"], "c", "const char *text = \"text\";\n"),
        (
            vec!["C", "cc", "cpp", "cxx", "hh", "hpp", "hxx"],
            "cpp",
            "const char *text = \"text\";\n",
        ),
        (
            vec!["mts", "cts"],
            "typescript",
            "const text: string = 'text';\n",
        ),
    ] {
        for extension in extensions {
            let request = f
                .request(
                    &format!("source.{extension}"),
                    None,
                    text,
                    EvidenceSide::After,
                )
                .await;
            let result = f
                .owner
                .captured_syntax(&f.caller, request.clone())
                .await
                .unwrap();
            assert_eq!(result.language, language, "{extension}");
            assert_eq!(result.support, SyntaxSupport::TreeSitter, "{extension}");
            assert_eq!(result.queried_text, text);
            assert!(result.valid_for(&request));
            assert!(!result.highlights.is_empty(), "{extension}");
        }
    }
    f.owner.shutdown().await.unwrap();
}

#[tokio::test]
async fn bounded_cache_unknown_language_and_authority_rechecked_on_hits() {
    let f = Fixture::new().await;
    crate::storage::db::queries::identity::fixture_tool_visibility_subjects(&f.owner.database)
        .await
        .unwrap();
    let identity = IdentityService::new(f.owner.database.clone());
    let session = identity
        .issue_session("reader", auth_now().unwrap())
        .await
        .unwrap();
    let reader = LiveLanguageCaller::from_session(
        f.owner.runtime_id.clone(),
        identity.clone(),
        session.token,
    )
    .await
    .unwrap();
    assert!(!reader.verify().await.unwrap().is_admin());
    let session = identity
        .issue_session("owner", auth_now().unwrap())
        .await
        .unwrap();
    let stale_admin = LiveLanguageCaller::from_session(
        f.owner.runtime_id.clone(),
        identity.clone(),
        session.token.clone(),
    )
    .await
    .unwrap();
    identity.revoke_session(&session.token).await.unwrap();
    for n in 0..12 {
        let request = f
            .request(
                "snapshot.rs",
                None,
                &format!("fn value_{n}() {{}}\n"),
                EvidenceSide::After,
            )
            .await;
        assert!(f
            .owner
            .captured_syntax(&reader, request.clone())
            .await
            .is_err());
        assert!(f
            .owner
            .captured_syntax(&stale_admin, request.clone())
            .await
            .is_err());
        f.owner
            .captured_syntax(&f.caller, request.clone())
            .await
            .unwrap();
        assert!(f
            .owner
            .captured_syntax(&reader, request.clone())
            .await
            .is_err());
        let mut wrong_runtime = request;
        wrong_runtime.runtime_id = "another-runtime".into();
        assert!(f
            .owner
            .captured_syntax(&f.caller, wrong_runtime)
            .await
            .is_err());
    }
    assert_eq!(
        f.owner.captured.lock().unwrap().len(),
        MAX_CAPTURED_DOCUMENTS
    );
    let request = f
        .request(
            "snapshot.unknown",
            None,
            "exact\r\n中文🙂\n",
            EvidenceSide::After,
        )
        .await;
    let result = f
        .owner
        .captured_syntax(&f.caller, request.clone())
        .await
        .unwrap();
    assert!(result.valid_for(&request));
    assert_eq!(result.support, SyntaxSupport::PlainText);
    assert!(result.highlights.is_empty());
    assert_eq!(result.queried_text, "exact\r\n中文🙂\n");
    assert_eq!(
        f.owner.grammars.lock().unwrap().len(),
        1,
        "only real supported grammars cached"
    );
    f.owner.shutdown().await.unwrap();
    assert!(f.owner.captured.lock().unwrap().is_empty());
}
#[tokio::test]
async fn cached_evidence_requires_current_owner_and_the_same_immutable_message_bytes() {
    let f = Fixture::new().await;
    let request = f
        .request(
            "snapshot.rs",
            None,
            "fn captured() {}\n",
            EvidenceSide::After,
        )
        .await;
    let first = f
        .owner
        .captured_syntax(&f.caller, request.clone())
        .await
        .unwrap();
    assert_eq!(first.queried_text, "fn captured() {}\n");
    let pool = f.owner.database.sqlite_pool().unwrap();
    sqlx::query("update users set enabled=false where id='owner'")
        .execute(pool)
        .await
        .unwrap();
    assert!(
        f.owner
            .captured_syntax(&f.caller, request.clone())
            .await
            .is_err(),
        "cache hit cannot preserve a disabled owner's authority"
    );
    sqlx::query("update users set enabled=true where id='owner'")
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(
        f.owner
            .captured_syntax(&f.caller, request.clone())
            .await
            .unwrap(),
        first
    );
    let replacement = serde_json::to_string(&ToolPresentation {
        kind: ToolPresentationKind::Write,
        target: Some("snapshot.rs".into()),
        after: Some("fn different() {}\n".into()),
        ..Default::default()
    })
    .unwrap();
    sqlx::query("update messages set tool_presentation_json=$1 where chat_id=$2 and id=$3")
        .bind(replacement)
        .bind(f.chat)
        .bind(request.evidence.message_id)
        .execute(pool)
        .await
        .unwrap();
    assert!(
        f.owner
            .captured_syntax(&f.caller, request.clone())
            .await
            .is_err(),
        "cached tree cannot substitute for original stored presentation revision"
    );
    sqlx::query("delete from messages where chat_id=$1 and id=$2")
        .bind(f.chat)
        .bind(request.evidence.message_id)
        .execute(pool)
        .await
        .unwrap();
    assert!(
        f.owner.captured_syntax(&f.caller, request).await.is_err(),
        "missing original evidence never falls back to a tree or today's file"
    );
    f.owner.shutdown().await.unwrap();
}

#[tokio::test]
async fn subrange_spans_are_absolute_clipped_and_scalar_aligned() {
    let f = Fixture::new().await;
    let text = "fn main() { let s = \"é🙂中文\"; }\n";
    let mut request = f
        .request("snapshot.rs", None, text, EvidenceSide::After)
        .await;
    let start = text.find("🙂").unwrap() as u32;
    request.range = ByteRange {
        start,
        end: start + "🙂中".len() as u32,
    };
    let result = f
        .owner
        .captured_syntax(&f.caller, request.clone())
        .await
        .unwrap();
    assert_eq!(result.queried_text, "🙂中");
    assert!(result.valid_for(&request));
    assert!(result
        .highlights
        .iter()
        .any(|s| s.capture.starts_with("string")));
    request.range.start += 1;
    assert!(f.owner.captured_syntax(&f.caller, request).await.is_err());
    f.owner.shutdown().await.unwrap();
}
