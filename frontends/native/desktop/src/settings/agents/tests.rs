use super::editor::{set_group, tool_mode, Menu};
use super::model::{chosen, shown_effort, Pick};
use super::*;
use gpui::{AppContext, TestAppContext};
use kanto_contracts::configuration::{
    AgentSuccessor, AGENT_TOOL_GROUPS, READ_ONLY_AGENT_TOOL_GROUPS,
};
use kanto_contracts::providers::pools::{AliasDraft, PoolDraft};

fn session() -> Session {
    Session {
        machine: None,
        connection: kanto_client::http::HttpConnection::new("http://localhost:9", "test")
            .unwrap()
            .into(),
        runtime_id: "test".into(),
    }
}

fn agent(id: &str) -> StoredAgent {
    StoredAgent {
        id: id.into(),
        name: id.into(),
        description: String::new(),
        icon: String::new(),
        provider: "custom".into(),
        model: "model".into(),
        default_thinking_variant: String::new(),
        prompt: "saved".into(),
        is_main_agent: true,
        is_subagent: true,
        tools: None,
        tail: None,
        model_selection: None,
    }
}

fn saved(agents: Vec<StoredAgent>) -> Configuration {
    Configuration {
        revision: 1,
        agents,
        ..Default::default()
    }
}

fn page(cx: &mut TestAppContext) -> Entity<AgentsPage> {
    crate::settings::tests::runtime(cx);
    cx.new(|cx| {
        let trail = cx.new(|_| Trail::default());
        AgentsPage::new(session(), trail, cx)
    })
}

fn pool() -> PoolView {
    PoolView {
        id: "pool".into(),
        revision: 7,
        retired: false,
        default_provider: None,
        configuration: PoolDraft {
            label: "Research".into(),
            aliases: vec![AliasDraft {
                id: Some("alias".into()),
                slug: "opus".into(),
                label: "Opus".into(),
                declared_identity: "opus".into(),
                requirements: Default::default(),
                targets: vec![],
            }],
            ..Default::default()
        },
    }
}

#[gpui::test]
fn agent_action_label(cx: &mut TestAppContext) {
    crate::settings::tests::runtime(cx);
    let (page, cx) = cx.add_window_view(|_, cx| {
        let trail = cx.new(|_| Trail::default());
        AgentsPage::new(session(), trail, cx)
    });
    page.update(cx, |page, cx| page.show(saved(Vec::new()), cx));
    cx.run_until_parked();
    let label = cx
        .debug_bounds("Add agent")
        .expect("the Add agent label is drawn");
    assert!(label.size.width > gpui::px(0.) && label.size.height > gpui::px(0.));
    cx.simulate_click(label.center(), gpui::Modifiers::default());
    page.read_with(cx, |page, cx| {
        assert!(page.busy || page.editor.is_some() || crate::toast::shown(cx).is_some());
    });
}

#[gpui::test]
fn list_and_agent_page_render_in_every_state(cx: &mut TestAppContext) {
    crate::settings::tests::runtime(cx);
    let page = cx.add_window(|_, cx| {
        let trail = cx.new(|_| Trail::default());
        AgentsPage::new(session(), trail, cx)
    });
    page.update(cx, |page, window, cx| {
        let _ = page.render(window, cx);
        page.show(saved(vec![]), cx);
        let _ = page.render(window, cx);
        let off = StoredAgent {
            is_main_agent: false,
            is_subagent: false,
            ..agent("b")
        };
        page.show(saved(vec![agent("a"), off]), cx);
        let _ = page.render(window, cx);
        page.open("a", cx);
        let _ = page.render(window, cx);
        page.set_tool_mode(2, cx);
        page.set_reread(true, cx);
        for menu in [Menu::More] {
            page.set_menu(Some(menu), cx);
            let _ = page.render(window, cx);
        }
        page.set_menu(None, cx);
        page.editor.as_mut().unwrap().ask = Some(Ask::Delete);
        let _ = page.render(window, cx);
        page.editor.as_mut().unwrap().ask = None;
        page.open_draft(new_agent("new".into()), cx);
        let _ = page.render(window, cx);
        page.request_close(None, cx);
        assert!(page.editor.is_none());
        let _ = page.render(window, cx);
    })
    .unwrap();
}

#[test]
fn problems_read_as_the_page_says_them() {
    let others = [agent("a"), agent("b")];
    let named = |name: &str| StoredAgent {
        name: name.into(),
        ..agent("a")
    };
    assert_eq!(problem(&named("  "), &others), Some("Give it a name."));
    assert_eq!(problem(&named("B"), &others), Some("That name is taken."));
    let long = "x".repeat(MAX_AGENT_NAME_BYTES + 1);
    assert_eq!(problem(&named(&long), &others), Some("Use a shorter name."));
    let no_model = StoredAgent {
        provider: String::new(),
        model: String::new(),
        ..agent("a")
    };
    assert_eq!(
        problem(&no_model, &others),
        Some("Subagents need a model or a pool.")
    );
    let chat_only = StoredAgent {
        is_subagent: false,
        ..no_model
    };
    assert_eq!(problem(&chat_only, &others), None);
    let outside = StoredAgent {
        tail: Some(TailFile {
            path: "../notes.md".into(),
            every_turns: 10,
        }),
        ..agent("a")
    };
    assert_eq!(
        problem(&outside, &others),
        Some("Use a file inside the project.")
    );
    assert_eq!(problem(&agent("a"), &others), None);
}

#[test]
fn delete_says_where_bots_and_chats_go() {
    let heir = Some(AgentSuccessor {
        id: "b".into(),
        name: "Builder".into(),
    });
    let text = |successor: Option<AgentSuccessor>, bot_count| {
        deletion_text(Some(&AgentDeletion {
            revision: 3,
            successor,
            bot_count,
        }))
    };
    assert_eq!(text(heir.clone(), 0), "Chats using it move to Builder.");
    assert_eq!(text(heir.clone(), 1), "Its bot moves to Builder.");
    assert_eq!(text(heir, 3), "Its 3 bots move to Builder.");
    assert_eq!(text(None, 1), "Its bot has no agent to move to.");
    assert_eq!(text(None, 2), "Its 2 bots have no agent to move to.");
    assert_eq!(text(None, 0), "");
    assert_eq!(deletion_text(None), "");
}

#[test]
fn roles_and_effort_are_never_empty() {
    assert_eq!(roles(&agent("a")), "Chats · Subagent");
    let off = StoredAgent {
        is_main_agent: false,
        is_subagent: false,
        ..agent("a")
    };
    assert_eq!(roles(&off), "Not in use");
    assert_eq!(shown_effort("", &[]), "Medium");
    assert_eq!(shown_effort("Default", &["Low", "Medium"]), "Medium");
    assert_eq!(shown_effort("", &["Low", "High"]), "Low");
    assert_eq!(shown_effort("High", &["Low"]), "High");
}

#[test]
fn tool_groups_pick_all_read_only_or_custom() {
    assert_eq!(tool_mode(None), 0);
    let read_only: Vec<String> = vec!["web".into(), "read".into()];
    assert_eq!(tool_mode(Some(read_only.as_slice())), 1);
    let mut tools = None;
    set_group(&mut tools, "shell", false);
    let list = tools.clone().unwrap();
    assert_eq!(list.len(), AGENT_TOOL_GROUPS.len() - 1);
    assert!(!list.iter().any(|tool| tool == "shell"));
    assert_eq!(tool_mode(tools.as_deref()), 2);
    set_group(&mut tools, "shell", true);
    set_group(&mut tools, "shell", true);
    assert_eq!(tools.as_ref().unwrap().len(), AGENT_TOOL_GROUPS.len());
    let mut kept = Some(vec!["file_read".to_owned()]);
    set_group(&mut kept, "web", true);
    assert_eq!(kept, Some(vec!["file_read".to_owned(), "web".to_owned()]));
}

#[gpui::test]
fn list_meta_names_the_default_purpose_model_and_effort(cx: &mut TestAppContext) {
    let page = page(cx);
    page.update(cx, |page, cx| {
        let default = StoredAgent {
            is_subagent: false,
            provider: String::new(),
            model: String::new(),
            ..agent("coding")
        };
        let reviewer = StoredAgent {
            is_main_agent: false,
            description: "\nReviews code after a change\nand more".into(),
            model: "review-model".into(),
            default_thinking_variant: "High".into(),
            ..agent("reviewer")
        };
        page.show(saved(vec![default.clone(), reviewer.clone()]), cx);
        assert_eq!(page.agent_meta(&default), "Default · Medium");
        assert_eq!(
            page.agent_meta(&reviewer),
            "Reviews code after a change · review-model · High"
        );
    });
}

#[gpui::test]
fn turning_off_the_last_chat_agent_asks_first(cx: &mut TestAppContext) {
    let page = page(cx);
    page.update(cx, |page, cx| {
        let other = StoredAgent {
            is_main_agent: false,
            ..agent("b")
        };
        page.show(saved(vec![agent("a"), other]), cx);
        page.open("a", cx);
        page.set_main(false, cx);
        let editor = page.editor.as_ref().unwrap();
        assert_eq!(editor.ask, Some(Ask::LastChat));
        assert!(editor.draft.is_main_agent);
        page.turn_off(cx);
        let editor = page.editor.as_ref().unwrap();
        assert_eq!(editor.ask, None);
        assert!(!editor.draft.is_main_agent);
    });
}

#[gpui::test]
fn a_failed_save_keeps_the_typing_and_says_so_in_the_toast(cx: &mut TestAppContext) {
    let page = page(cx);
    page.update(cx, |page, cx| {
        page.show(saved(vec![agent("a")]), cx);
        page.open("a", cx);
        let editor = page.editor.as_ref().unwrap();
        editor
            .name
            .update(cx, |input, cx| input.set_text("Reviewer", cx));
        let sent = editor.current(cx);
        page.finish_save(sent.clone(), false, Err(ClientError::InvalidRequest), cx);
        let editor = page.editor.as_ref().unwrap();
        assert_eq!(editor.error, None);
        assert_eq!(
            crate::toast::shown(cx).as_deref(),
            Some("Couldn't save this agent.")
        );
        assert_eq!(editor.failed.as_ref(), Some(&sent));
        assert_eq!(editor.name.read(cx).text(), "Reviewer");
        assert_eq!(page.saved_agent("a").unwrap().name, "a");
        page.finish_save(sent, false, Err(ClientError::Conflict), cx);
        let editor = page.editor.as_ref().unwrap();
        assert_eq!(editor.error, Some("Agents changed elsewhere."));
    });
}

#[gpui::test]
fn a_saved_change_lands_and_renames_the_page(cx: &mut TestAppContext) {
    let page = page(cx);
    page.update(cx, |page, cx| {
        page.show(saved(vec![agent("a")]), cx);
        page.open("a", cx);
        page.editor
            .as_ref()
            .unwrap()
            .name
            .update(cx, |input, cx| input.set_text("Reviewer", cx));
        let sent = StoredAgent {
            name: "Reviewer".into(),
            ..agent("a")
        };
        let mut updated = saved(vec![sent.clone()]);
        updated.revision = 2;
        page.finish_save(sent, false, Ok(updated), cx);
        let editor = page.editor.as_ref().unwrap();
        assert!(editor.saved_tick.is_some());
        assert_eq!(editor.error, None);
        assert_eq!(page.saved.as_ref().unwrap().revision, 2);
        let trail = page.trail.read(cx);
        let crumb = trail.on(Page::Agents).last().unwrap();
        assert_eq!(crumb.label.as_ref(), "Reviewer");
    });
}

#[gpui::test]
fn a_clean_page_follows_changes_made_elsewhere(cx: &mut TestAppContext) {
    let page = page(cx);
    page.update(cx, |page, cx| {
        page.show(saved(vec![agent("a"), agent("b")]), cx);
        page.open("a", cx);
        let mut newer = saved(vec![
            StoredAgent {
                name: "Renamed".into(),
                ..agent("a")
            },
            agent("b"),
        ]);
        newer.revision = 2;
        page.show(newer.clone(), cx);
        let editor = page.editor.as_ref().unwrap();
        assert_eq!(editor.name.read(cx).text(), "Renamed");
        editor
            .name
            .update(cx, |input, cx| input.set_text("Typed", cx));
        newer.revision = 3;
        newer.agents[0].prompt = "elsewhere".into();
        page.show(newer.clone(), cx);
        assert_eq!(page.editor.as_ref().unwrap().name.read(cx).text(), "Typed");
        let older = saved(vec![]);
        page.show(older, cx);
        assert_eq!(page.saved.as_ref().unwrap().revision, 3);
    });
}

#[gpui::test]
fn a_new_agent_asks_before_it_is_discarded(cx: &mut TestAppContext) {
    let page = page(cx);
    page.update(cx, |page, cx| {
        page.show(saved(vec![agent("a")]), cx);
        page.open_draft(new_agent("new".into()), cx);
        let editor = page.editor.as_ref().unwrap();
        assert!(!editor.added);
        assert!(editor.stack.is_none());
        assert_eq!(editor.draft.default_thinking_variant, "Medium");
        page.request_close(None, cx);
        assert!(page.editor.is_none());
        page.open_draft(new_agent("new".into()), cx);
        page.editor
            .as_ref()
            .unwrap()
            .name
            .update(cx, |input, cx| input.set_text("Scout", cx));
        page.request_close(None, cx);
        assert_eq!(page.editor.as_ref().unwrap().ask, Some(Ask::Discard));
        page.dismiss_ask(cx);
        assert_eq!(page.editor.as_ref().unwrap().ask, None);
        page.request_close(None, cx);
        page.discard(cx);
        assert!(page.editor.is_none());
    });
}

#[gpui::test]
fn picking_a_pool_model_names_it_and_finds_it_again(cx: &mut TestAppContext) {
    let page = page(cx);
    page.update(cx, |page, cx| {
        page.show(saved(vec![agent("a")]), cx);
        page.finish_catalog_refresh(None, Some(vec![pool()]), cx);
        let mut subagent = agent("a");
        let choices = page.model_choices(&subagent);
        assert!(choices.iter().all(|choice| choice.label != "Chat's model"));
        let pool_pick = choices[0].pick.clone();
        Pick::apply(pool_pick, &mut subagent);
        assert_eq!(page.selected_model_label(&subagent), "Research · Opus");
        assert_eq!(chosen(&choices, &subagent), Some(0));
        let chat = StoredAgent {
            is_subagent: false,
            ..subagent.clone()
        };
        let choices = page.model_choices(&chat);
        assert_eq!(choices[0].label, "Chat's model");
        let mut own = chat;
        Pick::apply(None, &mut own);
        assert_eq!(page.selected_model_label(&own), "Chat's model");
        assert_eq!(chosen(&choices, &own), Some(0));
        page.finish_catalog_refresh(Some(vec![]), Some(vec![]), cx);
        assert_eq!(
            page.selected_model_label(&subagent),
            "Pool model unavailable"
        );
        assert!(page.model_missing(&subagent));
    });
}

#[gpui::test]
fn reread_and_tools_change_the_draft(cx: &mut TestAppContext) {
    let page = page(cx);
    page.update(cx, |page, cx| {
        page.show(saved(vec![agent("a")]), cx);
        page.open("a", cx);
        page.set_reread(true, cx);
        let editor = page.editor.as_ref().unwrap();
        assert_eq!(editor.draft.tail, Some(TailFile::default()));
        assert_eq!(editor.tail_path.read(cx).text(), "tail.md");
        editor
            .tail_path
            .update(cx, |input, cx| input.set_text("notes/context.md", cx));
        let path = editor.current(cx).tail.unwrap().path;
        assert_eq!(path, "notes/context.md");
        page.set_reread(false, cx);
        assert_eq!(page.editor.as_ref().unwrap().draft.tail, None);
        page.set_tool_mode(1, cx);
        let read_only: Vec<String> = READ_ONLY_AGENT_TOOL_GROUPS
            .iter()
            .map(|id| (*id).into())
            .collect();
        assert_eq!(page.editor.as_ref().unwrap().draft.tools, Some(read_only));
        page.set_tool_mode(2, cx);
        page.set_tool("edit", true, cx);
        let editor = page.editor.as_ref().unwrap();
        assert!(editor.custom_tools);
        assert_eq!(tool_mode(editor.draft.tools.as_deref()), 2);
        page.set_tool_mode(0, cx);
        assert_eq!(page.editor.as_ref().unwrap().draft.tools, None);
    });
}

#[test]
fn a_file_is_missing_only_when_every_project_says_it_is_not_there() {
    use super::editor::tail_missing;
    assert!(tail_missing(&[Ok(false), Ok(false)]));
    assert!(!tail_missing(&[Ok(false), Ok(true)]));
    assert!(
        !tail_missing(&[Ok(false), Err(ClientError::Offline)]),
        "a project that couldn't answer keeps the line quiet"
    );
    assert!(tail_missing(&[]), "no project has it when there are none");
}

#[gpui::test]
fn a_duplicate_takes_its_prompt_stack_once_it_is_added(cx: &mut TestAppContext) {
    crate::settings::tests::runtime(cx);
    let page = page(cx);
    page.update(cx, |page, cx| {
        page.show(saved(vec![agent("a")]), cx);
        let copy = StoredAgent {
            name: "a copy".into(),
            ..agent("b")
        };
        page.open_draft(copy.clone(), cx);
        page.editor.as_mut().unwrap().stack_from = Some("a".into());
        // A failed add keeps the source, so the next Add agent still copies the stack.
        page.finish_save(copy.clone(), true, Err(ClientError::InvalidRequest), cx);
        assert_eq!(
            page.editor.as_ref().unwrap().stack_from.as_deref(),
            Some("a")
        );
        page.finish_save(copy.clone(), true, Ok(saved(vec![agent("a"), copy])), cx);
        assert!(page.editor.is_none());
    });
}
