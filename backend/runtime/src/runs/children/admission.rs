//! Atomic admission: worker chat, assignment, run, parent notification and, for
//! a background worker, the report it owes its parent.
use crate::runs::context::AdmittedRunRequest;
use crate::storage::db::queries::runs::{
    children as child_queries, root_reports as report_queries,
};
use kanto_contracts::runs::AgentEvent;

#[allow(clippy::too_many_arguments)]
pub(super) async fn create(
    context: &crate::runs::coordinator::RunContext<'_>,
    parent: &str,
    parent_json: &str,
    root: &str,
    id: &str,
    depth: i64,
    background: bool,
    previous: Option<&str>,
    isolation: bool,
    tool_call_id: Option<&str>,
    project_agent: Option<crate::runs::project_agent::ProjectAgentDelegation<'_>>,
    mut request: AdmittedRunRequest,
) -> anyhow::Result<AdmittedRunRequest> {
    let database = context.database;
    let frozen_parent = AdmittedRunRequest::decode_stored_snapshot(parent_json)?;
    // Keep the worker's own instructions, but retain the Bot's permissions and hooks.
    request.bot_id = frozen_parent.bot_id.clone();
    request.bot_memory = frozen_parent.bot_memory;
    if let Some(bot) = frozen_parent.memory_bot_id() {
        request.memory_bot = Some(bot.into());
        request.memory_chat = Some(frozen_parent.memory_chat.unwrap_or(frozen_parent.chat_id));
    }
    // A child works on the same engine as the parent that started it.
    request.engine = frozen_parent.engine.clone();
    // A subagent may use exactly what its parent may use, never more.
    request.secret_names = if project_agent.is_none() {
        frozen_parent.secret_names.clone()
    } else {
        vec![]
    };
    if let Some(target) = project_agent {
        anyhow::ensure!(
            target.matches_child(&frozen_parent, &request),
            "Project message scope changed."
        );
        request.memory_chat = None;
        request.memory_bot = None;
        request.bot_memory = None;
    } else {
        crate::policy::access::require_child(&frozen_parent, &request)?;
    }
    crate::policy::access::require_bound(database, &frozen_parent, parent, frozen_parent.chat_id)
        .await?;
    let principal = request
        .execution_principal
        .clone()
        .ok_or_else(|| anyhow::anyhow!("Child has no authority."))?;
    let role = crate::identity::IdentityService::new(database.clone())
        .user_role(&principal)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Child authority is no longer enabled."))?;
    let verified = crate::identity::Principal::verified(principal.clone(), role);
    let name = crate::runs::workers::name(&request);
    let task = request
        .prompt
        .trim()
        .lines()
        .next()
        .unwrap_or_default()
        .trim();
    let task = crate::runs::coordinator::utf8_prefix(task, 1024);
    let title =
        crate::storage::db::queries::conversations::chats::chat_title(&format!("{name} · {task}"));
    let event = serde_json::to_string(&AgentEvent::ChildRunStarted {
        run_id: id.into(),
        agent_id: request.agent_id.clone().unwrap_or_default(),
        agent_name: name.to_owned(),
        task,
        depth,
    })?;
    // Lock the root before the parent, as subtree cancellation does. In SQLite
    // this first write acquires the writer reservation before any read snapshot.
    let mut tx = database.transaction().await?;
    let alive = child_queries::lock_root(&mut tx, root).await?;
    anyhow::ensure!(alive == 1, "Root stopped before child admission.");
    let alive =
        child_queries::lock_parent(&mut tx, parent, parent_json, depth - 1, &principal).await?;
    anyhow::ensure!(
        alive == 1,
        "Parent changed or delegation authority was revoked."
    );
    if let Some(target) = project_agent {
        target
            .require_in(&mut tx, &frozen_parent, parent, tool_call_id)
            .await?;
    }
    // The parent lock above holds SQLite's writer, so a pause that committed first
    // is seen here, and a pause that follows waits until this admission commits.
    if frozen_parent.workflow.is_some()
        && crate::storage::db::queries::workflows::run_paused_in(&mut tx, parent).await?
    {
        return Err(crate::workflows::DispatchPaused.into());
    }
    crate::storage::db::queries::tasks::require_dispatch_in(
        &mut tx,
        parent,
        request.workflow.is_none(),
    )
    .await?;
    // The root lock serializes worker capacity with subtree cancellation.
    if let Some(limit) = child_queries::worker_limit(&mut tx, root)
        .await?
        .filter(|_| request.workflow.is_none())
    {
        let active = child_queries::active_worker_count(&mut tx, root).await?;
        anyhow::ensure!(active < limit, "Accepted parallel-worker limit reached.");
    }
    if let Some(workflow) = &request.workflow {
        crate::workflows::require_capture_in(&mut tx, &verified, workflow.get()?).await?;
    }
    let project: Option<i64> = if let Some(directory) = &request.project_directory_id {
        if project_agent.is_some() {
            use crate::storage::db::queries::projects;
            // A registered directory can be granted before anyone has opened
            // it as a project. Link only the destination, without selecting it.
            let (mut directory, _, _) =
                projects::visible_workspace_in(&mut tx, &principal, Some(directory), None)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("Child project grant is unavailable."))?;
            match directory.record_id {
                Some(project) => Some(project),
                None => Some(
                    crate::projects::selection::link(
                        &mut tx,
                        &verified,
                        &mut directory,
                        None,
                        None,
                    )
                    .await?
                    .id,
                ),
            }
        } else {
            match child_queries::project_for_directory(&mut tx, directory, &principal).await? {
                Some(project) => Some(project),
                None => {
                    anyhow::ensure!(
                        child_queries::is_scratch_directory(&mut tx, directory, &principal).await?,
                        "Child project grant is unavailable."
                    );
                    None
                }
            }
        }
    } else {
        None
    };
    let chat = if let Some(previous) = previous {
        child_queries::continuable_chat(&mut tx, previous, &principal)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Worker already continued or is no longer available."))?
    } else {
        child_queries::insert_chat(&mut tx, &title, project).await?
    };
    request.chat_id = chat;
    let assignment = child_queries::insert_message(&mut tx, chat, &request.prompt).await?;
    request.memory_settings = if project_agent.is_none() {
        frozen_parent.memory_settings.clone()
    } else {
        None
    };
    let provisional = request.encode_snapshot()?;
    child_queries::insert_child_run(&mut tx, id, chat, &provisional, parent, root, depth).await?;
    crate::storage::db::queries::conversations::link_run_input(&mut tx, assignment, id).await?;
    if let Some(previous) = previous {
        child_queries::link_attempt(&mut tx, id, previous).await?;
    }
    crate::runs::admission::freeze_prepared_child_in(
        &mut tx,
        context,
        &verified,
        id,
        &mut request,
        isolation,
        project_agent,
    )
    .await?;
    anyhow::ensure!(
        crate::storage::db::queries::runs::chat_admission::freeze_queued_request(
            &mut tx,
            id,
            &principal,
            &provisional,
            &request.encode_snapshot()?,
        )
        .await?,
        "Child snapshot changed before acceptance."
    );
    if let Some(call_id) = tool_call_id {
        let tool_name = if project_agent.is_some() {
            crate::runs::project_agent::NAME
        } else {
            "subagent_start"
        };
        crate::storage::db::queries::runs::events::attach_worker_start_in(
            &mut tx, parent, call_id, tool_name, id,
        )
        .await?;
    }
    crate::storage::db::queries::runs::events::append_serialized_in(&mut tx, parent, &event)
        .await?;
    if background {
        // The row is the durable fact that this worker reports back; its own
        // terminal write completes it, whichever path settles the worker.
        report_queries::expect_in(&mut tx, id, frozen_parent.chat_id).await?;
    }
    crate::storage::db::queries::live::announce_run_change_in(&mut tx, id).await?;
    tx.commit().await?;
    Ok(request)
}

/// Capacity is already held by the canonical queued child. Its physical owner
/// keeps recovery out while the checkout is created, then binds only this
/// backend-created checkout before any worker provider/tool dispatch.
pub(super) async fn attach_worktree(
    context: &crate::runs::coordinator::RunContext<'_>,
    id: &str,
    original: &AdmittedRunRequest,
    updated: &AdmittedRunRequest,
) -> anyhow::Result<()> {
    let mut tx = context.database.write_transaction().await?;
    crate::storage::db::queries::runs::original_authority::bind_child_worktree_in(
        &mut tx, id, original, updated,
    )
    .await?;
    anyhow::ensure!(
        crate::storage::db::queries::runs::chat_admission::freeze_queued_request(
            &mut tx,
            id,
            original.execution_principal.as_deref().unwrap_or_default(),
            &original.encode_snapshot()?,
            &updated.encode_snapshot()?,
        )
        .await?,
        "Queued child changed before checkout attachment."
    );
    tx.commit().await
}

#[cfg(test)]
mod tests {
    use super::super::child_execution_tests::original_fixture;
    use super::*;
    use kanto_contracts::runs::access::AccessScope;

    #[tokio::test]
    async fn child_admission_rejects_scope_expansion_without_persisting_a_child() {
        let fixture = original_fixture::fixture().await;
        let database = &fixture.resources.store.database;
        let mut configuration =
            crate::configuration::service::load(database, fixture.caller.principal())
                .await
                .unwrap();
        configuration.preferences.subagents_enabled = true;
        configuration.set_primary_agent_prompt_text(original_fixture::CUSTOM.into());
        configuration
            .agents
            .push(kanto_contracts::configuration::StoredAgent {
                tools: None,
                id: "fixture-worker".into(),
                name: "Independent worker".into(),
                is_main_agent: false,
                is_subagent: true,
                description: String::new(),
                icon: String::new(),
                provider: "custom".into(),
                model: "original-model".into(),
                default_thinking_variant: "Default".into(),
                prompt: original_fixture::WORKER.into(),
                tail: None,
                model_selection: None,
            });
        let mut main = configuration.agents.last().unwrap().clone();
        main.id = "fixture-main".into();
        main.name = "Independent main".into();
        main.is_main_agent = true;
        main.is_subagent = false;
        configuration.agents.push(main);
        crate::configuration::service::save_verified(
            &fixture.resources,
            &fixture.caller,
            configuration,
        )
        .await
        .unwrap();
        sqlx::query("insert into bots(id,principal_id,name,icon,instructions,agent_id,thinking_variant,ask_first,created_at) values('origin-bot',$1,'Bot','','private Bot prompt','fixture-main','Default','[]','0')")
            .bind(fixture.caller.principal().user_id()).execute(database.sqlite_pool().unwrap()).await.unwrap();
        let mut intent = original_fixture::intent();
        intent.bot_id = Some("origin-bot".into());
        intent.access_scope = AccessScope::ReadOnly;
        let accepted = fixture.queue_intent(intent, "parent").await;
        let context = fixture.context();
        let parent = crate::runs::service::load_execution(database, &accepted.run_id)
            .await
            .unwrap()
            .unwrap()
            .1;
        let parent_json = parent.encode_snapshot().unwrap();
        crate::runs::service::require_current_authority(database, "parent")
            .await
            .unwrap();
        assert!(crate::runs::lifecycle::mark_running(database, "parent")
            .await
            .unwrap());
        let worker = crate::runs::admission::worker_profile(&parent, "fixture-worker").unwrap();
        let prepared = crate::runs::admission::prepare_worker(
            database,
            &context.data_dir,
            &context.credential_store,
            &context.credentials,
            &context.handles,
            &parent,
            worker,
            "  Inspect 雪\r\nline\rfinal ▎\n\n",
        )
        .await
        .unwrap();
        for scope in [AccessScope::WorkspaceWrite, AccessScope::FullAccess] {
            let mut child = prepared.clone();
            child.access_scope = Some(scope);
            let error = create(
                &context,
                "parent",
                &parent_json,
                "parent",
                "blocked-child",
                1,
                false,
                None,
                false,
                None,
                None,
                child,
            )
            .await
            .unwrap_err();
            assert!(error.to_string().contains("equal or narrower"));
            assert!(crate::storage::db::queries::runs::agent_run_execution(
                database,
                "blocked-child"
            )
            .await
            .unwrap()
            .is_none());
        }
        // Equal read-only delegation records the same restriction before execution.
        let child = create(
            &context,
            "parent",
            &parent_json,
            "parent",
            "inspect-child",
            1,
            false,
            None,
            false,
            None,
            None,
            prepared,
        )
        .await
        .unwrap();
        assert_eq!(child.access_scope(), Some(AccessScope::ReadOnly));
        let events = crate::runs::events::events_after(database, "parent", 0)
            .await
            .unwrap();
        assert!(events.iter().any(|(_, event)| matches!(
            event,
            AgentEvent::ChildRunStarted { agent_name: name, task, .. }
                if name == "Independent worker" && task == "Inspect 雪"
        )));
        let stored =
            crate::storage::db::queries::runs::agent_run_execution(database, "inspect-child")
                .await
                .unwrap()
                .unwrap()
                .1;
        assert_eq!(
            AdmittedRunRequest::decode_stored_snapshot(&stored).unwrap(),
            child
        );
        crate::runs::service::require_current_authority(database, "inspect-child")
            .await
            .unwrap();
        assert_eq!(child.bot_id(), Some("origin-bot"));
        assert_ne!(child.chat_id, parent.chat_id);
        assert!(child
            .memory_settings
            .as_ref()
            .is_none_or(|memory| !memory.settings.layers.agent));
        assert_eq!(
            child.prompt.as_bytes(),
            "  Inspect 雪\r\nline\rfinal ▎\n\n".as_bytes()
        );
        assert_eq!(
            child.instructions.as_deref().unwrap().as_bytes(),
            original_fixture::worker_instructions(&[original_fixture::WORKER]).as_bytes()
        );
        sqlx::query("update bots set ask_first='[\"commands\"]' where id='origin-bot'")
            .execute(database.sqlite_pool().unwrap())
            .await
            .unwrap();
        assert!(
            crate::runs::service::require_current_authority(database, "inspect-child")
                .await
                .is_err()
        );
        fixture
            .resources
            .store
            .identity()
            .revoke_session(&fixture.token)
            .await
            .unwrap();
        fixture.fresh().await.verify().await.unwrap();
        assert!(
            crate::runs::service::require_current_authority(database, "parent")
                .await
                .is_err()
        );
        assert!(
            crate::runs::service::require_current_authority(database, "inspect-child")
                .await
                .is_err()
        );
        assert_eq!(
            crate::storage::db::queries::runs::agent_run_execution(database, "inspect-child")
                .await
                .unwrap()
                .unwrap()
                .1,
            stored
        );
        assert_eq!(
            fixture.calls.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "admission did not create a second effect loop"
        );
        fixture.close().await;
    }
}
