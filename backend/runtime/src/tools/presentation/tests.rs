use super::*;

fn call(name: &str, arguments: Value) -> ToolCall {
    ToolCall {
        id: "test".into(),
        name: name.into(),
        arguments,
    }
}

#[tokio::test]
async fn blank_and_oversized_plans_have_no_review_body() {
    for arguments in [
        json!({"objective":"Work", "steps":[{"action":" "}]}),
        json!({"objective":"x".repeat(256 * 1024), "steps":[{"action":"Work"}]}),
    ] {
        assert!(plan_markdown(&arguments).is_none());
        let view = presentation(&call("propose_plan", arguments)).await;
        assert!(view.after.is_none());
    }
    assert!(plan_markdown(&json!({"objective":"Work", "steps":[{"action":"Do it"}]})).is_some());
}

#[tokio::test]
async fn builtins_have_semantic_presentations() {
    use ToolPresentationKind::*;
    for (name, arguments, kind, title, target) in [
        (
            "file_write",
            json!({"path":" a.txt "}),
            Write,
            "Write",
            Some(" a.txt "),
        ),
        ("todo_list", json!({}), Todo, "Todo list", None),
        (
            "command_list",
            json!({}),
            Command,
            "Background commands",
            None,
        ),
        (
            "command_output",
            json!({"job_id":"job-1"}),
            Command,
            "Background output",
            None,
        ),
        ("subagent_list", json!({}), Delegate, "Delegate", None),
        ("subagent_message", json!({}), Delegate, "Delegate", None),
        ("subagent_stop", json!({}), Delegate, "Delegate", None),
        (
            "web_search",
            json!({"query":"rust tools"}),
            Search,
            "Search web",
            Some("rust tools"),
        ),
        (
            "exec",
            json!({"code":"\n  \n  await file.read('a');\n2"}),
            Command,
            "Run code",
            Some("await file.read('a');"),
        ),
        ("exec", json!({"code":" \n "}), Command, "Run code", None),
    ] {
        let view = presentation(&call(name, arguments)).await;
        assert_eq!(
            (view.kind, view.title.as_str(), view.target.as_deref()),
            (kind, title, target),
            "{name}"
        );
        assert_eq!(view.parent_call_id, None);
    }
    let view = presentation(&call("exec", json!({"code":"α".repeat(100)}))).await;
    assert_eq!(view.target.unwrap(), "α".repeat(80));
}

#[test]
fn command_excerpt_retains_status_and_tail_without_cutting_unicode() {
    let call = call("command_run", json!({"command":"test"}));
    let result = ok(format!(
        "exit_code: 1\n{}\nstderr: failing regression 🐎",
        "α".repeat(30000)
    ));
    let selected = inference_output(&call, &result);
    assert!(selected.starts_with("exit_code: 1"));
    assert!(selected.ends_with("stderr: failing regression 🐎"));
    assert!(selected.contains("bytes omitted"));
    assert!(selected.chars().count() < 24000);
    assert_eq!(inference_output(&call, &ok("short\n")), "short\n");
    let result = ok("α".repeat(20000));
    assert!(inference_output(&call, &result).contains("[8000 bytes omitted]"));
}

#[test]
fn typed_unknown_effect_is_not_a_definite_failure() {
    assert_eq!(
        outcome(&unknown("Not confirmed")),
        kanto_contracts::runs::ToolOutcome::Unknown
    );
    assert_eq!(
        outcome(&failed("Refused before dispatch")),
        kanto_contracts::runs::ToolOutcome::Failure
    );
}
