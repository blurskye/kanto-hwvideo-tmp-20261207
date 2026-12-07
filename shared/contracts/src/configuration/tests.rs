use super::*;

#[test]
fn default_main_agent_is_sisyphus_else_the_first_main_agent() {
    assert_eq!(
        default_main_agent_id([("writer", true), ("coding", true)]),
        Some("coding")
    );
    assert_eq!(
        default_main_agent_id([("coding", false), ("writer", true), ("reviewer", true)]),
        Some("writer")
    );
    assert_eq!(
        default_main_agent_id([("coding", false), ("helper", false)]),
        None
    );
    assert_eq!(
        default_main_agent_id(std::iter::empty::<(&str, bool)>()),
        None
    );
}

#[test]
fn machine_name_is_required_and_bounded_without_repurposing_owner_name() {
    let mut value = serde_json::to_value(Configuration::default()).unwrap();
    value["preferences"]["display_name"] = "Owner".into();
    let snapshot: Configuration = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(snapshot.machine_name, None);
    assert_eq!(snapshot.preferences.display_name, "Owner");
    value.as_object_mut().unwrap().remove("machine_name");
    assert!(serde_json::from_value::<Configuration>(value).is_err());
    for invalid in [
        "".to_owned(),
        "   ".into(),
        "two\nlines".into(),
        "a".repeat(65),
    ] {
        assert!(!valid_machine_name(&invalid), "{invalid:?}");
    }
    assert!(valid_machine_name("Office machine"));
    assert!(valid_machine_name(&"界".repeat(64)));
}

#[test]
fn compaction_is_defaulted_and_rejects_unknown_policies() {
    let mut value = serde_json::to_value(AppPreferences::default()).unwrap();
    value.as_object_mut().unwrap().remove("model_rules");
    let preferences = serde_json::from_value::<AppPreferences>(value.clone()).unwrap();
    assert_eq!(
        preferences.model_rules.all.compaction(),
        CompactionMode::Kanto
    );
    value["model_rules"] = serde_json::json!({"*": {"compaction": "provider"}});
    let preferences = serde_json::from_value::<AppPreferences>(value.clone()).unwrap();
    assert_eq!(
        preferences.model_rules.all.compaction(),
        CompactionMode::Provider
    );
    value["model_rules"]["*"]["compaction"] = "silently-fallback".into();
    assert!(serde_json::from_value::<AppPreferences>(value).is_err());
}
#[test]
fn codemode_defaults_to_only_and_refuses_retired_names() {
    let mut value = serde_json::to_value(AppPreferences::default()).unwrap();
    assert_eq!(
        AppPreferences::default().model_rules.all.codemode(),
        Codemode::Only
    );
    for (name, mode) in [
        ("off", Codemode::Off),
        ("on", Codemode::On),
        ("only", Codemode::Only),
    ] {
        value["model_rules"] = serde_json::json!({"*": {"codemode": name}});
        let preferences = serde_json::from_value::<AppPreferences>(value.clone()).unwrap();
        assert_eq!(preferences.model_rules.all.codemode(), mode);
        assert_eq!(
            serde_json::to_value(preferences).unwrap()["model_rules"]["*"]["codemode"],
            name
        );
    }
    for retired in ["json", "hybrid", "scripts_only"] {
        value["model_rules"]["*"]["codemode"] = retired.into();
        assert!(
            serde_json::from_value::<AppPreferences>(value.clone()).is_err(),
            "{retired} must not load"
        );
    }
}
#[test]
fn tail_defaults_and_validation_do_not_grant_arbitrary_filesystem_access() {
    let default: TailFile = serde_json::from_str("{}").unwrap();
    assert_eq!(default, TailFile::default());
    assert_eq!(default.every_turns, 10);
    assert!(default.valid());
    for path in [
        "/etc/passwd",
        "../tail.md",
        "a/../tail.md",
        "./tail.md",
        "a//tail.md",
        "tail.md/",
        "a\\tail.md",
        "tail\n.md",
        "",
    ] {
        assert!(
            !TailFile {
                path: path.into(),
                ..Default::default()
            }
            .valid(),
            "{path:?}"
        );
    }
    for every_turns in [0, 1001, u16::MAX] {
        assert!(!TailFile {
            every_turns,
            ..Default::default()
        }
        .valid());
    }
    assert!(TailFile {
        path: "notes/tail.md".into(),
        every_turns: 1
    }
    .valid());
}

#[test]
fn stored_agent_uses_the_current_configuration_shape() {
    let mut value = serde_json::json!({
        "id": "lead",
        "name": "Lead",
        "description": "",
        "icon": "",
        "provider": "",
        "model": "",
        "default_thinking_variant": "",
        "prompt": ""
    });
    let agent: StoredAgent = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(agent.id, "lead");
    assert!(agent.is_main_agent);
    assert!(!agent.is_subagent);
    assert!(serde_json::to_value(agent).unwrap().get("engine").is_none());
    value["engine"] = "codex".into();
    assert!(serde_json::from_value::<StoredAgent>(value).is_err());
}
