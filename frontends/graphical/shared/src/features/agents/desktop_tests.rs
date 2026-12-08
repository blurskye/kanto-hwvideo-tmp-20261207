//! The Agents page: rows, one agent's page and its route.
use super::desktop::AgentsView;
use super::page::{deletion_text, problems, roles, set_group, tool_mode};
use super::state::{agent_from_store, AgentsPage};
use super::*;
use kanto_contracts::configuration::{
    AgentDeletion, AgentSuccessor, Configuration, StoredAgent, TailFile,
};

fn stored(id: &str, name: &str, main: bool, sub: bool, model: &str) -> StoredAgent {
    StoredAgent {
        tools: None,
        id: id.into(),
        name: name.into(),
        is_main_agent: main,
        is_subagent: sub,
        description: String::new(),
        icon: "agent".into(),
        provider: if model.is_empty() {
            String::new()
        } else {
            "gone".into()
        },
        model: model.into(),
        model_selection: None,
        default_thinking_variant: "Medium".into(),
        prompt: String::new(),
        tail: None,
    }
}

fn roster() -> Vec<StoredAgent> {
    let mut atlas = stored("atlas", "Atlas", false, true, "retired-model");
    atlas.description = "Reviews code after a change\nand more".into();
    vec![
        stored("coding", "Sisyphus", true, false, ""),
        atlas,
        stored("idle", "Idle", false, false, ""),
        stored("unnamed", "", false, false, ""),
    ]
}

fn render_in(compact: bool, item: Option<String>) -> String {
    fn scene((compact, item): (bool, Option<String>)) -> Element {
        let app = use_signal(|| {
            let mut s = AppState::default();
            let agents = roster();
            s.configuration = Some(Configuration {
                revision: 3,
                agents: agents.clone(),
                ..Default::default()
            });
            s.agents.items = agents.into_iter().map(agent_from_store).collect();
            s
        });
        let page = use_signal(AgentsPage::default);
        rsx! { AgentsView { app, page, active: true, compact, item, on_open: move |_| {}, on_close: move |_| {} } }
    }
    let mut dom = VirtualDom::new_with_props(scene, (compact, item));
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}

fn render(item: Option<String>) -> String {
    render_in(false, item)
}

#[test]
fn list_rows_show_default_what_it_is_for_model_effort_and_only_problems() {
    let html = render(None);
    for text in [
        "Add agent",
        "Sisyphus",
        "Default · Medium",
        "Atlas",
        "Reviews code after a change · retired-model · Medium",
        "Model unavailable",
        "Idle",
        "Off",
    ] {
        assert!(html.contains(text), "missing {text}: {html}");
    }
    // Agents have no face: every row is its name only, and like every row
    // that opens a page (the mock's Row) it ends in a chevron.
    assert!(!html.contains("sk-avatar"), "{html}");
    assert!(!html.contains("bot-avatar"), "{html}");
    assert!(html.contains("sk-chevron"), "{html}");
    // Autosave: no save bar, no Save button, no tabs.
    assert!(!html.contains("Unsaved agent changes"), "{html}");
    assert!(!html.contains(">Save<"), "{html}");
    assert!(!html.contains("<select"), "{html}");
}

#[test]
fn an_agent_opens_as_one_page_in_the_lists_place() {
    let html = render(Some("coding".into()));
    for text in [
        "Sisyphus",
        "Chats",
        "Use in chats",
        "Use as a subagent",
        "Model",
        "Instructions",
        "Tools",
        "Can use",
        "All tools",
        "Read only",
        "Custom",
        "More actions",
    ] {
        assert!(html.contains(text), "missing {text}: {html}");
    }
    // One scroll: no tabs, no dialog, no footer for an added agent.
    for gone in [
        "General",
        "role=\"dialog\"",
        ">Save<",
        ">Cancel<",
        "Add agent",
        "avatar-camera",
        "Reasoning",
    ] {
        assert!(!html.contains(gone), "{gone} still shows: {html}");
    }
    // A chat agent has no "When to use it" and picks no model of its own.
    assert!(!html.contains("When to use it"), "{html}");
    assert!(
        !html.contains("What it runs on when it is handed work"),
        "{html}"
    );
}

#[test]
fn a_subagent_page_has_when_to_use_it_its_model_and_says_it_is_unavailable() {
    let html = render(Some("atlas".into()));
    for text in [
        "When to use it",
        "Reviews code after a change",
        "What it runs on when it is handed work",
        "Use a pool",
        "This model isn",
    ] {
        assert!(html.contains(text), "missing {text}: {html}");
    }
    assert!(html.contains("Subagent"), "{html}");
}

#[test]
fn the_phone_covers_the_list_with_the_same_page() {
    let html = render_in(true, Some("atlas".into()));
    assert!(html.contains("Add agent"), "the list stays behind: {html}");
    assert!(html.contains("inert"), "{html}");
    assert!(html.contains("When to use it"), "{html}");
    assert!(html.contains("aria-label=\"Back\""), "{html}");
}

#[test]
fn an_unnamed_agent_says_to_name_it() {
    let html = render(Some("unnamed".into()));
    assert!(html.contains("Give it a name."), "{html}");
    assert!(html.contains("Not in use"), "{html}");
}

#[test]
fn a_missing_agent_says_so() {
    let html = render(Some("gone".into()));
    assert!(html.contains("This agent no longer exists."), "{html}");
}

#[test]
fn agent_detail_route_opens_the_agents_page_with_the_item() {
    match "/settings/agents/coding".parse::<crate::routes::AppRoute>() {
        Ok(crate::routes::AppRoute::SettingsDetail { section, item }) => {
            assert_eq!((section.as_str(), item.as_str()), ("agents", "coding"));
        }
        _ => panic!("agent detail did not parse"),
    }
    let mut nav = crate::features::settings::Navigation::new("agents", true);
    nav.route("agents", true, false, Some("coding".into()));
    assert_eq!(
        nav.page,
        crate::features::settings::catalog::DesktopPage::Agents
    );
    assert_eq!(nav.item.as_deref(), Some("coding"));
}

#[test]
fn tools_use_the_machines_groups() {
    assert_eq!(tool_mode(None), 0);
    let read = vec!["web".to_owned(), "read".to_owned()];
    assert_eq!(tool_mode(Some(&read)), 1);
    let mut tools = None;
    // Turning one group off starts from every group.
    set_group(&mut tools, "shell", false);
    let list = tools.clone().unwrap();
    assert_eq!(list.len(), 6);
    assert!(!list.iter().any(|tool| tool == "shell"));
    assert_eq!(tool_mode(tools.as_deref()), 2);
    set_group(&mut tools, "shell", true);
    assert_eq!(
        tools
            .as_ref()
            .unwrap()
            .iter()
            .filter(|tool| *tool == "shell")
            .count(),
        1
    );
    // Custom can come down to read-only, which reads as Read only.
    let mut tools = Some(vec!["read".to_owned()]);
    set_group(&mut tools, "web", true);
    assert_eq!(tool_mode(tools.as_deref()), 1);
}

#[test]
fn deleting_says_what_moves() {
    let heir = |name: &str| {
        Some(AgentSuccessor {
            id: "coding".into(),
            name: name.into(),
        })
    };
    let text = |successor: Option<AgentSuccessor>, bot_count: u64| {
        deletion_text(Some(&AgentDeletion {
            revision: 4,
            successor,
            bot_count,
        }))
    };
    assert_eq!(text(heir("Sisyphus"), 1), "Its bot moves to Sisyphus.");
    assert_eq!(text(heir("Sisyphus"), 3), "Its 3 bots move to Sisyphus.");
    assert_eq!(text(None, 1), "Its bot has no agent to move to.");
    assert_eq!(text(None, 2), "Its 2 bots have no agent to move to.");
    assert_eq!(
        text(heir("Sisyphus"), 0),
        "Chats using it move to Sisyphus."
    );
    assert_eq!(text(None, 0), "");
    assert_eq!(deletion_text(None), "");
}

#[test]
fn problems_match_what_the_machine_refuses() {
    let mut s = AppState::default();
    s.agents.items = roster().into_iter().map(agent_from_store).collect();
    assert_eq!(problems(&s, "coding").first(), None);
    s.agents.items[0].name = " atlas ".into();
    assert_eq!(problems(&s, "coding").first(), Some("That name is taken."));
    s.agents.items[0].name = "   ".into();
    assert_eq!(problems(&s, "coding").first(), Some("Give it a name."));
    s.agents.items[1].model.clear();
    assert_eq!(
        problems(&s, "atlas").first(),
        Some("Subagents need a model or a pool.")
    );
    s.agents.items[2].tail = Some(TailFile {
        path: "../secrets.md".into(),
        every_turns: 10,
    });
    assert_eq!(
        problems(&s, "idle").first(),
        Some("Use a file inside the project.")
    );
    s.agents.items[2].tail = Some(TailFile::default());
    assert_eq!(problems(&s, "idle").first(), None);
}

#[test]
fn roles_read_as_the_subtitle() {
    let mut agent = agent_from_store(stored("a", "A", true, true, "m"));
    assert_eq!(roles(&agent), "Chats · Subagent");
    agent.is_main_agent = false;
    assert_eq!(roles(&agent), "Subagent");
    agent.is_subagent = false;
    assert_eq!(roles(&agent), "Not in use");
}
