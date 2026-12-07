//! Verified request extraction only. Runtime owns role, epochs and effects.
use super::http::Credential;
use dioxus::server::axum::http::StatusCode;
use kanto_runtime::identity::caller::{AuthenticatedCaller, CallerRefusal};
use kanto_runtime::{identity::Principal, machines::DeviceAuthority, resources::RuntimeResources};

/// Called by auth/http AFTER its origin/session/expectation checks. A principal
/// extension alone cannot mint continuation authority. Device proof is the
/// opaque authority from ApplicationRpc, not a Principal extension.
pub(super) async fn capture(
    resources: RuntimeResources,
    expected: &Principal,
    credential: Option<&Credential>,
    device: Option<DeviceAuthority>,
) -> Result<AuthenticatedCaller, StatusCode> {
    let caller = if let Some(device) = device {
        AuthenticatedCaller::from_device(resources.clone(), device).await
    } else {
        let credential = credential.ok_or(StatusCode::UNAUTHORIZED)?;
        AuthenticatedCaller::from_session(resources.clone(), credential.token().to_owned()).await
    }
    .map_err(|error| {
        if CallerRefusal::is_invalid(&error) && !resources.handles.lifecycle.is_stopping() {
            StatusCode::UNAUTHORIZED
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        }
    })?;
    if caller.principal() != expected || !caller.runtime_matches(&resources) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(caller)
}

pub(crate) fn requires_caller(path: &str) -> bool {
    matches!(
        path,
        "/api/auth/password"
            | "/api/connectors/save"
            | "/api/settings/model-serving/load"
            | "/api/conversations/desktop"
            | "/api/conversations/desktop/stream"
            | "/api/settings/model-serving/save"
            | "/api/settings/model-serving/keys/create"
            | "/api/settings/model-serving/keys/revoke"
            | "/api/connectors/switch"
            | "/api/connectors/lifecycle"
            | "/api/connectors/check"
            | "/api/connectors/pair/code"
            | "/api/connectors/pair/candidates"
            | "/api/connectors/test"
            | "/api/agent/context/inspect"
            | "/api/machines/pairing/create"
            | "/api/setup/machines/pair-code/create"
            | "/api/setup/machines/pair-code/redeem"
            | "/api/bots/chats"
            | "/api/settings/media/save"
            | "/api/media/cancel"
            | "/api/settings/network/save"
            | "/api/settings/mcp/discover"
            | "/api/settings/permissions/save"
            | "/api/lsp/register"
            | "/api/settings/mcp/configure"
            | "/api/settings/mcp/save"
            | "/api/settings/mcp/import"
            | "/api/settings/mcp/remove"
            | "/api/workspaces/register"
            | "/api/conversations/project"
            | "/api/conversations/place"
            | "/api/provider/exported-tools/update"
            | "/api/settings/extensions/install"
            | "/api/settings/extensions/configure"
            | "/api/settings/extensions/rollback"
            | "/api/settings/extensions/uninstall"
            | "/api/hooks/save"
            | "/api/hooks/enable"
            | "/api/hooks/delete"
            | "/api/hooks/duplicate"
            | "/api/hooks/import"
            | "/api/conversations/jobs/stop"
            | "/api/settings/skills/install"
            | "/api/settings/skills/update"
            | "/api/settings/skills/remove"
            | "/api/settings/skills/transfer"
            | "/api/settings/skills/enable"
            | "/api/settings/network/user-agent/save"
            | "/api/machines/devices/revoke"
            | "/api/app/device-profile/read"
            | "/api/app/device-profile/save"
            | "/api/workspaces/chat/read"
            | "/api/workspaces/chat/prepare"
            | "/api/conversations/goal/create"
            | "/api/conversations/goal/save"
            | "/api/app/chat/runtime/save"
            | "/api/attachments/copy"
            | "/api/attachments/start"
            | "/api/attachments/append"
            | "/api/attachments/finish"
            | "/api/attachments/cancel"
            | "/api/attachments/retire"
            | "/api/attention/dismiss"
            | "/api/provider/accounts/connect"
            | "/api/provider/accounts/refresh"
            | "/api/provider/accounts/update"
            | "/api/provider/accounts/delete"
            | "/api/provider/usage/report"
            | "/api/provider/usage/daily-costs"
            | "/api/provider/usage/requests"
            | "/api/provider/usage/accounts"
            | "/api/provider/reset/redeem"
            | "/api/provider/reset/refresh"
            | "/api/provider/reset/check"
            | "/api/provider/oauth/start"
            | "/api/provider/oauth/redirect"
            | "/api/provider/chat"
            | "/api/provider/chat/stream"
            | "/api/projects/open"
            | "/api/app/project/create"
            | "/api/projects/forget"
            | "/api/projects/access"
            | "/api/app/chat/create"
            | "/api/app/chat/fork"
            | "/api/bots/projects/made"
            | "/api/bots/context"
            | "/api/bots/hooks/count"
            | "/api/bots/changes/review"
            | "/api/bots/changes/file"
            | "/api/conversations/draft/save"
            | "/api/conversations/draft/recovered"
            | "/api/conversations/draft/recovered/discard"
            | "/api/projects/rename"
            | "/api/projects/browse"
            | "/api/projects/clone"
            | "/api/projects/new"
            | "/api/projects/github/repos"
            | "/api/projects/relocate"
            | "/api/projects/tool-counts"
            | "/api/settings/secrets/projects/grant"
            | "/api/settings/secrets/spaces/save"
            | "/api/settings/secrets/spaces/delete"
            | "/api/settings/secrets/projects/spaces/save"
            | "/api/app/model-rules/save"
            | "/api/app/configuration/save"
            | "/api/app/configuration/agents/delete"
            | "/api/app/prompts/list"
            | "/api/app/prompts/file/exists"
            | "/api/app/prompts/read"
            | "/api/app/prompts/save"
            | "/api/app/prompts/delete"
            | "/api/app/prompts/stack/read"
            | "/api/app/prompts/stack/preview"
            | "/api/app/prompts/stack/preview-draft"
            | "/api/app/prompts/stack/save"
            | "/api/app/prompts/stack/reorder"
            | "/api/setup/status"
            | "/api/setup/projects/suggest"
            | "/api/setup/complete"
            | "/api/setup/defaults"
            | "/api/setup/reset"
            | "/api/app/configuration/operations/submit"
            | "/api/app/configuration/operations/status"
            | "/api/settings/context/memory/operations/submit"
            | "/api/settings/context/memory/operations/status"
            | "/api/settings/context/memory/initialize-embedding"
            | "/api/settings/context/memory/reembed"
            | "/api/settings/context/memory/meaning"
            | "/api/settings/context/memory/ask"
            | "/api/settings/context/memory/ask-scoped"
            | "/api/settings/context/memory/search-meaning"
            | "/api/settings/context/memory/forget"
            | "/api/settings/context/memory/file/read"
            | "/api/memory/remember"
            | "/api/memory/update"
            | "/api/memory/invalidate"
            | "/api/memory/forget"
            | "/api/v2/tasks/submit"
            | "/api/provider/pools/save"
            | "/api/provider/pools/retire"
            | "/api/provider/pools/duplicate"
            | "/api/settings/schedules/save"
            | "/api/settings/schedules/pause"
            | "/api/settings/schedules/retire"
            | "/api/settings/schedules/run-now"
            | "/api/settings/schedules/decide"
            | "/api/workflows/definitions/save"
            | "/api/workflows/definitions/retire"
            | "/api/daemon/shutdown"
            | "/api/workflows/runs/start"
            | "/api/workflows/runs/pause"
            | "/api/workflows/runs/stop"
            | "/api/tasks/cancel"
            | "/api/tasks/steer"
            | "/api/agent/run/cancel"
            | "/api/v2/agent/run/start"
            | "/api/v3/agent/composer/submit"
            | "/api/v3/agent/composer/submission/status"
            | "/api/v3/agent/unsent/send"
            | "/api/v3/agent/run/retry"
            | "/api/v3/agent/run/retry/status"
            | "/api/v3/agent/run/snapshot"
            | "/api/v3/agent/run/stream"
            | "/api/agent/run/question/answer"
            | "/api/agent/run/question/dismiss"
            | "/api/conversations/access"
            | "/api/browser/session"
            | "/api/browser/downloads/save"
            | "/api/browser/profiles/change"
            | "/api/browser/adblock/change"
            | "/api/browser/data/clear"
            | "/api/settings/media/save"
            | "/api/bots/changes/discard"
            | "/api/bots/changes/discard-reviewed"
            | "/api/bots/changes/merge"
            | "/api/browser/session/grant"
            | "/api/browser/downloads/discard"
            | "/api/media/start"
            | "/api/media/dictate"
            | "/api/media/cancel"
            | "/api/calls/start"
            | "/api/calls/view"
            | "/api/calls/turn"
            | "/api/calls/interrupt"
            | "/api/calls/release"
            | "/api/calls/end"
            | "/api/calls/stream"
            | "/v1/chat/completions"
            | "/v1/responses"
            | "/v1/messages"
    ) || path.starts_with("/v1beta/models/")
        || (path.starts_with("/api/chats/")
            && (path.ends_with("/steer") || path.ends_with("/read")))
        || path.strip_prefix("/api/runs/").is_some_and(|path| {
            path.split_once('/')
                .is_some_and(|(_, action)| matches!(action, "resume-at-reset" | "resume"))
        })
        || path
            .strip_prefix("/api/bots/asks/")
            .is_some_and(|id| !id.is_empty() && !id.contains('/'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dioxus::server::axum::http::HeaderMap;

    #[test]
    fn actual_effect_routes_request_original_caller_proof() {
        for path in [
            "/api/auth/password",
            "/api/connectors/save",
            "/api/conversations/desktop",
            "/api/conversations/desktop/stream",
            "/api/settings/model-serving/load",
            "/api/settings/model-serving/save",
            "/api/settings/model-serving/keys/create",
            "/api/settings/model-serving/keys/revoke",
            "/api/connectors/switch",
            "/api/connectors/lifecycle",
            "/api/connectors/check",
            "/api/connectors/pair/code",
            "/api/connectors/pair/candidates",
            "/api/connectors/test",
            "/api/agent/context/inspect",
            "/api/machines/pairing/create",
            "/api/settings/media/save",
            "/api/media/cancel",
            "/api/settings/network/save",
            "/api/settings/mcp/discover",
            "/api/settings/permissions/save",
            "/api/settings/mcp/configure",
            "/api/settings/mcp/save",
            "/api/settings/mcp/import",
            "/api/settings/mcp/remove",
            "/api/workspaces/register",
            "/api/conversations/goal/create",
            "/api/conversations/goal/save",
            "/api/app/chat/runtime/save",
            "/api/conversations/project",
            "/api/conversations/place",
            "/api/attachments/retire",
            "/api/attention/dismiss",
            "/api/settings/skills/install",
            "/api/settings/skills/update",
            "/api/settings/skills/remove",
            "/api/settings/skills/transfer",
            "/api/settings/skills/enable",
            "/api/settings/network/user-agent/save",
            "/api/machines/devices/revoke",
            "/api/v2/tasks/submit",
            "/api/provider/pools/save",
            "/api/provider/pools/retire",
            "/api/provider/pools/duplicate",
            "/api/settings/schedules/save",
            "/api/settings/schedules/pause",
            "/api/settings/schedules/retire",
            "/api/settings/schedules/run-now",
            "/api/settings/schedules/decide",
            "/api/tasks/cancel",
            "/api/tasks/steer",
            "/api/workflows/runs/pause",
            "/api/workflows/runs/stop",
            "/api/agent/run/cancel",
            "/api/v2/agent/run/start",
            "/api/runs/run-1/resume-at-reset",
            "/api/runs/run-1/resume",
            "/api/v3/agent/composer/submit",
            "/api/v3/agent/composer/submission/status",
            "/api/v3/agent/unsent/send",
            "/api/v3/agent/run/retry",
            "/api/v3/agent/run/retry/status",
            "/api/v3/agent/run/snapshot",
            "/api/v3/agent/run/stream",
            "/api/agent/run/question/answer",
            "/api/agent/run/question/dismiss",
            "/api/conversations/access",
            "/api/browser/downloads/save",
            "/api/browser/profiles/change",
            "/api/browser/adblock/change",
            "/api/browser/data/clear",
            "/api/settings/media/save",
            "/api/bots/changes/discard",
            "/api/bots/changes/discard-reviewed",
            "/api/bots/changes/merge",
            "/api/browser/session/grant",
            "/api/browser/downloads/discard",
            "/api/media/start",
            "/api/media/dictate",
            "/api/media/cancel",
            "/api/app/configuration/operations/submit",
            "/api/app/configuration/operations/status",
            "/api/projects/open",
            "/api/projects/forget",
            "/api/projects/access",
            "/api/app/chat/create",
            "/api/app/chat/fork",
            "/api/bots/projects/made",
            "/api/conversations/draft/save",
            "/api/conversations/draft/recovered",
            "/api/conversations/draft/recovered/discard",
            "/api/projects/rename",
            "/api/projects/browse",
            "/api/projects/clone",
            "/api/projects/new",
            "/api/projects/github/repos",
            "/api/app/configuration/save",
            "/api/app/configuration/agents/delete",
            "/api/app/prompts/list",
            "/api/app/prompts/read",
            "/api/app/prompts/save",
            "/api/app/prompts/delete",
            "/api/app/prompts/stack/read",
            "/api/app/prompts/stack/save",
            "/api/app/prompts/stack/reorder",
            "/api/app/chat/runtime/save",
            "/api/settings/extensions/configure",
            "/api/provider/accounts/connect",
            "/api/provider/accounts/update",
            "/api/provider/accounts/delete",
            "/api/provider/exported-tools/update",
            "/api/app/project/create",
            "/api/provider/usage/report",
            "/api/provider/usage/requests",
            "/api/provider/usage/accounts",
            "/api/provider/reset/redeem",
            "/api/provider/reset/refresh",
            "/api/provider/reset/check",
            "/api/provider/accounts/refresh",
            "/api/provider/oauth/start",
            "/api/provider/oauth/redirect",
            "/api/provider/chat",
            "/api/provider/chat/stream",
            "/v1/chat/completions",
            "/v1/responses",
            "/v1/messages",
            "/v1beta/models/fixture:generateContent",
        ] {
            assert!(requires_caller(path), "{path}");
        }
        for path in [
            "/api/settings/context/memory/operations/submit",
            "/api/settings/context/memory/operations/status",
            "/api/settings/context/memory/initialize-embedding",
            "/api/settings/context/memory/meaning",
            "/api/memory/remember",
            "/api/memory/update",
            "/api/memory/invalidate",
            "/api/memory/forget",
        ] {
            assert!(requires_caller(path), "{path}");
        }
        for path in [
            "/api/app/configuration/load",
            "/api/provider/accounts/list",
            "/api/provider/accounts/operations",
            "/api/provider/usage",
            "/v1/models",
            "/v1beta/models",
            "/api/auth/login",
        ] {
            assert!(!requires_caller(path), "{path}");
        }
    }
    #[tokio::test]
    async fn signed_in_owner_can_retire_a_saved_file_and_dismiss_an_inbox_item() {
        use dioxus::server::axum::{body::Body, http::Request};
        use kanto_runtime::storage::installed::DurableStore;
        use serde_json::json;
        use tower::ServiceExt;

        let root =
            std::env::temp_dir().join(format!("kanto-caller-effects-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let store = DurableStore::connect_at("sqlite::memory:", &root)
            .await
            .unwrap();
        let identity = store.identity();
        identity
            .create_initial_admin("owner", "owner", "fixture", 1)
            .await
            .unwrap();
        let pool = store.database.sqlite_pool().unwrap();
        sqlx::raw_sql(
            "insert into workspaces(id,principal_id,label,path,device,inode)
                 values('folder','owner','Fixture','.','0','0');
             insert into attachments(id,name,content_type,original_size,compressed_data)
                 values('file','file.txt','text/plain',0,X'');
             insert into attachment_scopes(id,principal_id,workspace_id,sha256)
                 values('file','owner','folder','');",
        )
        .execute(pool)
        .await
        .unwrap();

        let chat = store.create_chat("Failed run fixture").await.unwrap();
        sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status) values('fixture',$1,$2,'failed','failed')")
            .bind(chat)
            .bind(json!({"execution_principal":"owner","prompt":"Failed run fixture"}).to_string())
            .execute(pool)
            .await
            .unwrap();

        let now = crate::auth::http::now().unwrap();
        let session = identity.issue_session("owner", now).await.unwrap();
        let resources = RuntimeResources::from_store(store.clone(), &root).unwrap();
        let security =
            crate::auth::http::HttpState::new(&store, root.clone(), "http://localhost").unwrap();
        let app = crate::host::router(crate::host::headless_frontend(), resources, security);
        for (path, body) in [
            (
                "/api/attachments/retire",
                json!({"project_directory_id":"folder","id":"file"}),
            ),
            (
                "/api/attention/dismiss",
                json!({"event_id":"run-failed:fixture"}),
            ),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(path)
                        .header("host", "localhost")
                        .header("content-type", "application/json")
                        .header("authorization", format!("Bearer {}", session.token))
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert!(
                response.status().is_success(),
                "{path}: {}",
                response.status()
            );
        }
        let retired: bool =
            sqlx::query_scalar("select retired from attachment_scopes where id='file'")
                .fetch_one(pool)
                .await
                .unwrap();
        assert!(retired);
        let seen: bool = sqlx::query_scalar(
            "select exists(select 1 from attention_seen where principal_id='owner' and event_id='run-failed:fixture')",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        assert!(seen);
        drop(app);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn principal_extension_is_not_authentication_and_original_session_stays_revocable() {
        let root = std::env::temp_dir().join(format!(
            "kanto-caller-ingress-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir(&root).unwrap();
        let store =
            kanto_runtime::storage::installed::DurableStore::connect_at("sqlite::memory:", &root)
                .await
                .unwrap();
        store
            .identity()
            .create_initial_admin("owner", "owner", "fixture", 1)
            .await
            .unwrap();
        let resources = RuntimeResources::from_store(store.clone(), &root).unwrap();
        let now = kanto_runtime::storage::unix_timestamp().unwrap() as i64;
        let session = store.identity().issue_session("owner", now).await.unwrap();
        let principal = store
            .identity()
            .authenticate(&session.token, now)
            .await
            .unwrap()
            .unwrap();
        assert!(capture(resources.clone(), &principal, None, None)
            .await
            .is_err());
        let credential = Credential::Bearer(session.token.clone());
        let caller = capture(resources.clone(), &principal, Some(&credential), None)
            .await
            .unwrap();
        assert!(caller.runtime_matches(&resources));
        let mut headers = HeaderMap::new();
        headers.insert(
            "authorization",
            format!("Bearer {}", session.token).parse().unwrap(),
        );
        let mut mixed = headers.clone();
        mixed.insert(
            "cookie",
            format!("{}={}", super::super::http::SESSION_COOKIE, session.token)
                .parse()
                .unwrap(),
        );
        assert!(matches!(
            super::super::http::credential(&mixed),
            Err(StatusCode::UNAUTHORIZED)
        ));
        let mut duplicate = headers;
        duplicate.append(
            "authorization",
            format!("Bearer {}", session.token).parse().unwrap(),
        );
        assert!(matches!(
            super::super::http::credential(&duplicate),
            Err(StatusCode::UNAUTHORIZED)
        ));
        store
            .identity()
            .revoke_session(&session.token)
            .await
            .unwrap();
        store.identity().issue_session("owner", now).await.unwrap();
        assert!(caller.verify().await.is_err());
        assert!(matches!(
            capture(resources, &principal, Some(&credential), None).await,
            Err(StatusCode::UNAUTHORIZED)
        ));
        std::fs::remove_dir_all(root).unwrap();
    }
}
