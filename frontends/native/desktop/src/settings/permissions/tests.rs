use super::*;
use gpui::{AppContext, TestAppContext};

fn session() -> Session {
    Session {
        machine: None,
        connection: kanto_client::http::HttpConnection::new("http://localhost:9", "test")
            .unwrap()
            .into(),
        runtime_id: "test".into(),
    }
}

fn saved(revision: i64) -> ToolPolicyView {
    ToolPolicyView {
        tools: vec!["command_run".into()],
        revision,
        policy: ToolPolicy {
            internet: true,
            rules: vec![ToolRule {
                tool: "command_run".into(),
                approval: ToolApproval::Off,
                previous_approval: None,
                projects: None,
                paths: Some(vec!["src".into()]),
                programs: None,
                hosts: None,
            }],
        },
    }
}

fn paths(page: &PermissionsPage) -> Entity<TextInput> {
    page.lists["command_run"][Restriction::Paths as usize]
        .clone()
        .unwrap()
}

#[gpui::test]
fn the_list_and_a_tool_page_render(cx: &mut TestAppContext) {
    let page = cx.add_window(|_, cx| {
        let trail = cx.new(|_| Trail::default());
        PermissionsPage::new(session(), trail, cx)
    });
    page.update(cx, |page, window, cx| {
        page.apply_saved(saved(1), cx);
        let _ = page.render(window, cx);
        page.open_tool("command_run".into(), cx);
        assert_eq!(page.editing.as_deref(), Some("command_run"));
        assert_eq!(page.trail.read(cx).on(Page::Tools).count(), 1);
        let _ = page.render(window, cx);
        page.leave_tool(cx);
        assert!(page.editing.is_none());
    })
    .unwrap();
}

#[test]
fn primary_tool_group_uses_web_order_and_keeps_external_rules_separate() {
    assert_eq!(
        MAIN_TOOLS,
        [
            "command_run",
            "file_patch",
            "web_fetch",
            "browser",
            "subagent_start",
            "todo_write"
        ]
    );
    assert!(external_tool("mcp:server:read"));
    assert!(external_tool("extension:files:read"));
    assert!(!external_tool("file_read"));
}

#[test]
fn a_tool_page_offers_the_mock_choices_and_limits() {
    let labels = |tool: &str| approval_choices(tool).map(|(_, label)| label);
    assert_eq!(labels("command_run"), ["Default", "Always allow", "Off"]);
    assert_eq!(labels("mcp:github:create"), ["Off", "On", "Always allow"]);
    let names = |rule: &ToolRule| {
        shown_limits(rule)
            .into_iter()
            .map(|restriction| limit_presentation(restriction).0)
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&default_rule("command_run")), ["Programs", "Folders"]);
    assert_eq!(names(&default_rule("file_patch")), ["Folders"]);
    assert_eq!(names(&default_rule("web_fetch")), ["Websites"]);
    assert!(names(&default_rule("subagent_start")).is_empty());
    let mut added = default_rule("mcp:github:create");
    added.hosts = Some(vec!["github.com".into()]);
    assert_eq!(names(&added), ["Websites"]);

    let mut rule = default_rule("command_run");
    assert_eq!(summary(&rule), "");
    rule.set_approval(ToolApproval::AlwaysAllow);
    rule.paths = Some(Vec::new());
    assert_eq!(summary(&rule), "Always allow · Limited");
}

#[gpui::test]
fn a_list_that_cannot_be_read_keeps_its_saved_value_and_says_so(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::toast::install(cx);
    });
    let page = cx.new(|cx| {
        let trail = cx.new(|_| Trail::default());
        PermissionsPage::new(session(), trail, cx)
    });
    page.update(cx, |page, cx| {
        let view = saved(1);
        page.apply_saved(view.clone(), cx);
        assert_eq!(page.rules_to_save(&view, cx), view.policy.rules);

        let input = paths(page);
        input.update(cx, |input, cx| input.set_text("src\n/etc", cx));
        let next = page.rules_to_save(&view, cx);
        assert_eq!(next[0].paths, Some(vec!["src".into()]));
        assert!(crate::toast::shown(cx).is_some_and(|text| text.starts_with("Folders: ")));
        assert!(page.told.is_some());

        input.update(cx, |input, cx| input.set_text("src\n\ntests/", cx));
        let next = page.rules_to_save(&view, cx);
        assert_eq!(next[0].paths, Some(vec!["src".into(), "tests".into()]));
        assert_eq!(page.rules[0].paths, next[0].paths);
        assert!(page.told.is_none());
    });
}

#[gpui::test]
fn a_rule_that_says_only_the_default_is_not_saved(cx: &mut TestAppContext) {
    let page = cx.new(|cx| {
        let trail = cx.new(|_| Trail::default());
        PermissionsPage::new(session(), trail, cx)
    });
    page.update(cx, |page, cx| {
        let view = saved(1);
        page.apply_saved(view.clone(), cx);
        page.rules[0] = default_rule("command_run");
        page.lists.remove("command_run");
        assert!(page.rules_to_save(&view, cx).is_empty());
    });
}

#[gpui::test]
fn typing_keeps_showing_until_a_lost_save_replaces_it(cx: &mut TestAppContext) {
    let page = cx.new(|cx| {
        let trail = cx.new(|_| Trail::default());
        PermissionsPage::new(session(), trail, cx)
    });
    page.update(cx, |page, cx| {
        page.apply_saved(saved(1), cx);
        let input = paths(page);
        input.update(cx, |input, cx| input.set_text("src\ntests", cx));
        page.typed(cx);
        page.apply(saved(2), cx);
        assert_eq!(page.base_revision, 1);
        assert_eq!(page.saved.as_ref().unwrap().revision, 2);
        assert_eq!(input.read(cx).text(), "src\ntests");

        // An older read changes nothing.
        page.apply(saved(1), cx);
        assert_eq!(page.saved.as_ref().unwrap().revision, 2);

        page.policy_read_finished(Ok(saved(3)), true, cx);
        assert!(page.pause.is_none());
        assert_eq!(page.base_revision, 3);
        assert_eq!(paths(page).read(cx).text(), "src");
    });
}
