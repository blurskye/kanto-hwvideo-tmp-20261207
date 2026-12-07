//! End-to-end project-message admission and effect scope against an owned peer.
use super::child_execution_tests::original_fixture;
use crate::{
    bots::grants,
    projects::{selection, Projects},
    runs::{lifecycle, project_agent, service},
    storage::db::{queries, test_support::TestDirectory},
};
use kanto_contracts::{
    bots::{BotProjects, NewBot, ProjectGrant, UpdateBot},
    configuration::default_main_agent_id,
    projects::ProjectTarget,
    providers::wire::ToolCall,
    runs::{access::AccessScope, AgentEvent, RunLifecycleState},
};
use serde_json::json;

enum Destination {
    RecordedCopy,
    FirstUseCopy,
}

#[tokio::test]
async fn a_bot_can_message_a_private_copy_of_another_project() {
    assert_destination_write(Destination::RecordedCopy).await;
}

#[tokio::test]
async fn a_bot_can_prepare_a_missing_copy_before_messaging_the_destination() {
    assert_destination_write(Destination::FirstUseCopy).await;
}

async fn assert_destination_write(destination: Destination) {
    let fixture = original_fixture::fixture().await;
    let db = &fixture.resources.store.database;
    let owner = fixture.caller.principal();
    let mut configuration = crate::configuration::service::load(db, owner)
        .await
        .unwrap();
    let main_id = default_main_agent_id(
        configuration
            .agents
            .iter()
            .map(|agent| (agent.id.as_str(), agent.is_main_agent)),
    )
    .unwrap()
    .to_owned();
    let main = configuration
        .agents
        .iter_mut()
        .find(|agent| agent.id == main_id)
        .unwrap();
    main.model_selection = None;
    main.provider = "custom".into();
    main.model = "original-model".into();
    crate::configuration::service::save_verified(
        &fixture.resources,
        &fixture.caller,
        configuration,
    )
    .await
    .unwrap();

    let workspace = TestDirectory::new();
    let mut directories = Vec::new();
    for (name, contents) in [
        ("source", "source contents"),
        ("target", "only in the target"),
    ] {
        let folder = workspace.join(name);
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("allowed.txt"), contents).unwrap();
        let path = folder.to_str().unwrap();
        let directory = if name == "source" {
            selection::select_for_caller(
                &fixture.caller,
                ProjectTarget::Directory(path.into()),
                None,
            )
            .await
            .unwrap()
            .directory
            .unwrap()
        } else {
            Projects::register_for_caller(&fixture.caller, path)
                .await
                .unwrap()
        };
        directories.push(directory);
    }
    let [source, target] = directories.as_slice() else {
        unreachable!()
    };

    assert!(source.record_id.is_some());
    assert!(
        target.record_id.is_none(),
        "destination was registered but not opened"
    );
    let target_grant = ProjectGrant::new(target.id.clone());
    let mut draft = NewBot {
        name: "Project messenger".into(),
        agent_id: main_id.clone(),
        projects: BotProjects::chosen(vec![ProjectGrant::new(source.id.clone()), target_grant]),
        ..NewBot::default()
    };
    let bot = crate::bots::create(db, owner, &draft).await.unwrap();
    let source_file = workspace.join("source").join("allowed.txt");
    let live_file = workspace.join("target").join("allowed.txt");
    let data_dir = &fixture.resources.data_dir;
    let copy = grants::copy_path(data_dir, &bot.id, &target.id);
    let destination_file = match destination {
        Destination::RecordedCopy => {
            // Provision as the owner fixture so messaging exercises reopening.
            grants::start_directory(db, data_dir, owner.user_id(), &bot, &target.id)
                .await
                .unwrap();
            let file = copy.join("allowed.txt");
            assert_eq!(
                std::fs::read_to_string(&file).unwrap(),
                "only in the target"
            );
            file
        }
        Destination::FirstUseCopy => {
            assert!(!copy.exists());
            assert!(queries::bots::copy_of(db, &bot.id, &target.id)
                .await
                .unwrap()
                .is_none());
            copy.join("allowed.txt")
        }
    };
    let mut intent = original_fixture::intent();
    intent.bot_id = Some(bot.id.clone());
    intent.project_directory_id = Some(source.id.clone());
    intent.access_scope = AccessScope::WorkspaceWrite;
    let accepted = fixture.queue_intent(intent, "project-messenger").await;
    let parent = service::load_execution(db, &accepted.run_id)
        .await
        .unwrap()
        .unwrap()
        .1;
    assert!(lifecycle::mark_running(db, &accepted.run_id).await.unwrap());

    let call = |project: &str| ToolCall {
        id: format!("message-{project}"),
        name: project_agent::NAME.into(),
        arguments: json!({
            "project_id": project,
            "message": "Write the project-message fixture file."
        }),
    };
    let context = fixture.context();
    assert!(project_agent::send(
        &context,
        &parent,
        &accepted.run_id,
        accepted.chat_id,
        0,
        &call("not-granted"),
    )
    .await
    .err()
    .unwrap()
    .to_string()
    .contains("no grant"));
    let target_call = call(&target.id);
    let mut refused = target_call.clone();
    refused.arguments["chat_id"] = json!(i64::MAX);
    assert!(project_agent::send(
        &context,
        &parent,
        &accepted.run_id,
        accepted.chat_id,
        0,
        &refused
    )
    .await
    .is_err());
    let child = project_agent::send(
        &context,
        &parent,
        &accepted.run_id,
        accepted.chat_id,
        0,
        &target_call,
    )
    .await
    .unwrap();
    assert_ne!(accepted.chat_id, child.chat_id);
    assert_eq!(
        queries::conversations::chat_project_id(db, accepted.chat_id)
            .await
            .unwrap(),
        source.record_id,
    );
    let destination = selection::for_chat(db, owner.user_id(), child.chat_id)
        .await
        .unwrap();
    assert_eq!(destination.directory.unwrap().id, target.id);
    assert_ne!(Some(destination.record.unwrap().id), source.record_id);
    assert_eq!(
        Projects::new(db.clone())
            .selected(owner)
            .await
            .unwrap()
            .as_deref(),
        Some(source.id.as_str()),
    );

    let snapshot = service::load_execution(db, &child.run_id)
        .await
        .unwrap()
        .unwrap()
        .1;
    assert_eq!(snapshot.agent_id(), Some(main_id.as_str()));
    assert_eq!(snapshot.project_directory_id(), Some(target.id.as_str()));
    assert_eq!(snapshot.access_scope(), Some(AccessScope::WorkspaceWrite));
    let tools = snapshot.allowed_tools.as_ref().unwrap();
    assert!(tools.iter().any(|tool| tool == "file_write"));
    assert!(!tools.iter().any(|tool| tool == "command_run"));
    assert_eq!(snapshot.project_message_grant, Some(false));

    original_fixture::terminal(db, &child.run_id).await;
    let events = crate::runs::events::events_after(db, &child.run_id, 0)
        .await
        .unwrap();
    assert_eq!(
        lifecycle::status(db, &child.run_id).await.unwrap(),
        Some(RunLifecycleState::Completed),
        "destination child events: {events:?}"
    );
    assert!(
        events.iter().any(|(_, event)| matches!(
            event,
            AgentEvent::ToolResult { name, ok: true, .. } if name == "file_write"
        )),
        "destination write did not succeed: {events:?}"
    );
    assert_eq!(
        std::fs::read_to_string(&destination_file).unwrap(),
        "written by the destination agent",
    );
    assert_eq!(
        std::fs::read_to_string(&source_file).unwrap(),
        "source contents"
    );
    {
        assert!(queries::bots::copy_of(db, &bot.id, &target.id)
            .await
            .unwrap()
            .is_some());
        assert_eq!(
            std::fs::read_to_string(&live_file).unwrap(),
            "only in the target",
        );
    }
    service::require_current_authority(db, &child.run_id)
        .await
        .unwrap();

    draft.projects.rows.remove(1);
    crate::bots::update(
        db,
        owner,
        &UpdateBot {
            id: bot.id,
            expected_revision: bot.revision,
            draft,
        },
    )
    .await
    .unwrap();
    assert!(service::require_current_authority(db, &child.run_id)
        .await
        .is_err());
    fixture.close().await;
}
