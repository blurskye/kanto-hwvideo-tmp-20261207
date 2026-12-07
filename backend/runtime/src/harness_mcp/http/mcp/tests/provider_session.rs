use super::*;

/// The names a provider sees in `tools/list`, in list order.
async fn listed(proof: &McpRequestProof, session: &str) -> Vec<String> {
    let catalog = proof
        .receive(&rpc(2, "tools/list", json!({})), Some(session))
        .await
        .unwrap()
        .payload
        .unwrap();
    catalog["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect()
}

async fn set_codemode(f: &original::Fixture, mode: kanto_contracts::configuration::Codemode) {
    let mut config =
        crate::configuration::service::load(&f.resources.store.database, f.caller.principal())
            .await
            .unwrap();
    config.preferences.model_rules.all.codemode = Some(mode);
    // A fresh install offers the built-in coding agent as a worker; turn it off so
    // the offered list is the backend's own tools.
    config.preferences.subagents_enabled = false;
    crate::configuration::service::save_verified(&f.resources, &f.caller, config)
        .await
        .unwrap();
}

#[tokio::test]
async fn session_offers_the_direct_tools_under_their_own_names() {
    let f = original::fixture().await;
    set_codemode(&f, kanto_contracts::configuration::Codemode::Off).await;
    let (run, _, lease, tools) = owned_session(&f, "session-direct-list", original::intent()).await;
    let (proof, session) = ready(&f, &tools).await;
    let names = listed(&proof, &session).await;
    assert_eq!(names, tools.offered_names());
    assert!(names.iter().any(|name| name == "file_read"));
    // Without exec, every eligible tool must be offered to the SDK up front.
    assert!(names.iter().any(|name| name == "list_projects"));
    assert!(!names.iter().any(|name| name.starts_with("kanto_")));
    assert!(
        !names.iter().any(|name| name == "exec"),
        "exec is offered only in On and Only modes"
    );
    tools.finish().await.unwrap();
    drop(lease);
    end(&f, &run).await;
    f.close().await;
}

#[tokio::test]
async fn session_in_only_mode_offers_exactly_exec() {
    let f = original::fixture().await;
    set_codemode(&f, kanto_contracts::configuration::Codemode::Only).await;
    let mut intent = original::intent();
    intent.access_scope = kanto_contracts::runs::access::AccessScope::FullAccess;
    let (run, _, lease, tools) = owned_session(&f, "session-only-exec", intent).await;
    assert_eq!(tools.offered_names(), ["exec"]);
    let (proof, session) = ready(&f, &tools).await;
    assert_eq!(listed(&proof, &session).await, ["exec"]);
    // Every other tool is called from JavaScript; the route refuses it by name.
    let by_name = proof
        .receive(
            &rpc(
                3,
                "tools/call",
                json!({"name":"file_read","arguments":{"path":"x"}}),
            ),
            Some(&session),
        )
        .await
        .unwrap()
        .payload
        .unwrap();
    assert_eq!(
        by_name["error"]["code"], -32602,
        "Only mode does not list file_read for a direct call"
    );
    // Tools the scripts reach remain the run's full captured catalog.
    assert!(tools
        .captured_tools()
        .iter()
        .any(|tool| tool.name == "file_read"));
    assert!(tools
        .captured_tools()
        .iter()
        .any(|tool| tool.name == "list_projects"));
    tools.finish().await.unwrap();
    drop(lease);
    end(&f, &run).await;
    f.close().await;
}

#[tokio::test]
async fn session_in_on_mode_offers_the_direct_list_and_exec() {
    let f = original::fixture().await;
    set_codemode(&f, kanto_contracts::configuration::Codemode::On).await;
    let mut intent = original::intent();
    intent.access_scope = kanto_contracts::runs::access::AccessScope::FullAccess;
    let (run, _, lease, tools) = owned_session(&f, "session-on-list", intent).await;
    let offered = tools.offered_names();
    assert!(offered.iter().any(|name| name == "exec"));
    assert!(offered.iter().any(|name| name == "file_read"));
    assert!(!offered.iter().any(|name| name == "list_projects"));
    let (proof, session) = ready(&f, &tools).await;
    assert_eq!(listed(&proof, &session).await, offered);
    tools.finish().await.unwrap();
    drop(lease);
    end(&f, &run).await;
    f.close().await;
}

#[tokio::test]
async fn restricted_agents_offer_only_their_granted_tools() {
    let f = original::fixture().await;
    set_codemode(&f, kanto_contracts::configuration::Codemode::Only).await;
    let mut config =
        crate::configuration::service::load(&f.resources.store.database, f.caller.principal())
            .await
            .unwrap();
    let agent = config
        .agents
        .iter_mut()
        .find(|agent| agent.is_main_agent)
        .unwrap();
    agent.tools = Some(vec!["file_read".into()]);
    let agent_id = agent.id.clone();
    crate::configuration::service::save_verified(&f.resources, &f.caller, config)
        .await
        .unwrap();
    let mut intent = original::intent();
    intent.agent_id = Some(agent_id);
    let (run, _, lease, tools) = owned_session(&f, "session-restricted", intent).await;
    assert_eq!(tools.offered_names(), ["file_read"]);
    assert_eq!(
        tools
            .captured_tools()
            .iter()
            .map(|tool| tool.name.as_str())
            .collect::<Vec<_>>(),
        ["file_read"]
    );
    let (proof, session) = ready(&f, &tools).await;
    let denied = proof
        .receive(
            &rpc(
                3,
                "tools/call",
                json!({"name":"command_run","arguments":{"command":"true"}}),
            ),
            Some(&session),
        )
        .await
        .unwrap()
        .payload
        .unwrap();
    assert_eq!(
        denied["error"]["code"], -32602,
        "a tool the agent was not granted is refused"
    );
    tools.finish().await.unwrap();
    drop(lease);
    end(&f, &run).await;
    f.close().await;
}

#[tokio::test]
async fn plan_mode_session_does_not_offer_mutating_command_tools() {
    let f = original::fixture().await;
    let mut intent = original::intent();
    intent.mode = kanto_contracts::runs::AgentRunMode::Plan;
    let (run, _, lease, tools) = owned_session(&f, "session-plan-list", intent).await;
    assert!(!tools
        .offered_names()
        .iter()
        .any(|name| name == "command_run"));
    assert!(!tools
        .captured_tools()
        .iter()
        .any(|tool| tool.name == "command_run"));
    tools.finish().await.unwrap();
    drop(lease);
    end(&f, &run).await;
    f.close().await;
}
