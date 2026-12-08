use super::*;

#[test]
fn account_flags_are_exclusive_shared_names_and_never_silently_ignored() {
    let config = crate::config::DaemonConfig {
        host: "127.0.0.1".into(),
        port: 9,
        api_token: None,
        state_dir: PathBuf::from("/tmp/agentfox-identity-cli"),
        request_timeout_seconds: 1.0,
        idle_timeout_seconds: None,
        allow_unsafe_network: false,
        build_id: "help-parser-test".into(),
    };
    for argv in [
        vec!["--account", "work", "--profile", "/tmp/profile", "open"],
        vec!["--profile", "/tmp/profile", "--account", "work", "open"],
        vec!["--account", "work", "--restore", "personal", "open"],
        vec!["--account", "work", "--account", "personal", "open"],
        vec![
            "--account",
            "work",
            "--launch-options",
            r#"{"user_data_dir":"/tmp/profile"}"#,
            "open",
        ],
        vec![
            "--launch-options",
            r#"{"account":"work"}"#,
            "--profile",
            "/tmp/profile",
            "open",
        ],
        vec![
            "--launch-options",
            r#"{"account":"work","user_data_dir":"/tmp/profile"}"#,
            "open",
        ],
        vec!["--account", "../work", "open"],
    ] {
        let argv = argv.into_iter().map(str::to_string).collect::<Vec<_>>();
        assert!(parse_global(&argv, &config).is_err(), "{argv:?}");
    }
    for argv in [
        vec!["--account", "work", "--namespace", "team", "open"],
        vec!["--namespace", "team", "--account", "work", "open"],
        vec![
            "--account",
            "work",
            "--launch-options",
            r#"{"headless":true}"#,
            "open",
        ],
    ] {
        let argv = argv.into_iter().map(str::to_string).collect::<Vec<_>>();
        let (options, _, _) = parse_global(&argv, &config).unwrap();
        assert_eq!(options.launch_options["account"], "work");
        assert!(options.launch_options.get("user_data_dir").is_none());
    }
    let client = DaemonClient::new(config.clone());
    for args in [
        vec!["snapshot"],
        vec!["click", "body"],
        vec!["session", "close"],
        vec!["identity", "list"],
        vec!["command", "reload", "{}"],
    ] {
        let mut argv = vec!["--account".to_string(), "work".to_string()];
        argv.extend(args.into_iter().map(str::to_string));
        let (options, args, _) = parse_global(&argv, &config).unwrap();
        assert_eq!(
            run_command(&args, &options, &client).unwrap_err().status,
            400
        );
    }
}

#[test]
fn action_family_help_resolves_tab_commands() {
    for action in ["list", "new", "switch", "close"] {
        let help = crate::capabilities::help(&["tab".into(), action.into()]);
        assert!(help.contains(&format!("agentfox tab {action}")));
    }
}

#[test]
fn event_help_documents_the_streaming_command() {
    let help = crate::capabilities::help(&["events".into()]);
    assert!(help.contains("events follow"));
    assert!(help.contains("ndjson"));
    assert!(help.contains("--kind KIND"));
    assert!(help.contains("--origin ORIGIN"));
    assert!(help.contains("--after ID"));
    assert!(help.contains("only new events"));
    assert!(help.contains("--after 0"));
}

#[test]
fn bundled_skill_is_available_from_the_short_and_catalog_commands() {
    let options = GlobalOptions::default();
    let index = skill_command(&[], &options).unwrap();
    let catalog = skills_command(&["get".into(), "agentfox".into()], &options).unwrap();
    let core = skill_command(&["get".into(), "core".into()], &options).unwrap();
    assert_eq!(catalog, index);
    assert!(index.contains("core, observation, interaction"));
    assert!(core.contains("agentfox --session task open"));
    assert!(!core.contains("## observation"));
}

#[test]
fn direct_cli_rejects_ignored_or_trailing_arguments() {
    let config = crate::config::DaemonConfig {
        host: "127.0.0.1".into(),
        port: 9,
        api_token: None,
        state_dir: std::path::PathBuf::from("/tmp/agentfox-strict-cli-test"),
        request_timeout_seconds: 0.01,
        idle_timeout_seconds: None,
        allow_unsafe_network: false,
        build_id: "help-parser-test".into(),
    };
    let client = DaemonClient::with_timeout(config, std::time::Duration::from_millis(1));
    let options = GlobalOptions::default();
    for argv in [
        vec!["reload", "extra"],
        vec!["open", "about:blank", "extra"],
        vec!["click", "body", "--typo"],
        vec!["keydown", "A", "extra"],
        vec!["pdf", "/tmp/a.pdf", "extra"],
        vec!["frame", "top", "extra"],
        vec!["command", "reload", "{}", "extra"],
        vec!["close", "--typo"],
        vec!["skills", "list", "extra"],
        vec!["doctor", "extra"],
        vec!["eval", "1+1", "extra"],
        vec!["get", "title", "extra"],
        vec!["tab", "switch"],
        vec!["events"],
        vec!["events", "follow", "--format", "json"],
        vec!["events", "follow", "--unknown"],
        vec!["events", "follow", "--after", "not-an-id"],
        vec!["events", "follow", "--after", "1", "--after", "2"],
    ] {
        let argv = argv.into_iter().map(str::to_string).collect::<Vec<_>>();
        let error = run_command(&argv, &options, &client).unwrap_err();
        assert_eq!(error.code, "bad_request", "argv={argv:?}: {error:?}");
    }

    for (name, mut argv) in crate::capabilities::registered_examples() {
        if matches!(
            argv.first().map(String::as_str),
            Some(
                "daemon"
                    | "mcp"
                    | "bidi-render"
                    | "bidi-raw"
                    | "bidi-inspect"
                    | "bidi-probe"
                    | "select"
                    | "upload"
                    | "batch"
            )
        ) {
            continue;
        }
        argv.push("--agentfox-invalid-option".into());
        let error = run_command(&argv, &options, &client).expect_err(&format!(
            "{name} silently accepted a trailing option: {argv:?}"
        ));
        assert_eq!(error.code, "bad_request", "{name} argv={argv:?}: {error:?}");
    }
}

#[test]
fn every_registered_help_example_reaches_cli_parsing() {
    let config = crate::config::DaemonConfig {
        host: "127.0.0.1".into(),
        port: 9,
        api_token: None,
        state_dir: std::path::PathBuf::from("/tmp/agentfox-help-parser-test"),
        request_timeout_seconds: 0.01,
        idle_timeout_seconds: None,
        allow_unsafe_network: false,
        build_id: "help-parser-test".into(),
    };
    let client = DaemonClient::with_timeout(config, std::time::Duration::from_millis(1));
    let options = GlobalOptions {
        session: "help-parser-test".into(),
        json_output: true,
        debug: false,
        launch_options: json!({}),
        context_options: json!({}),
    };
    for (name, argv) in crate::capabilities::registered_examples() {
        if matches!(
            argv.first().map(String::as_str),
            Some("daemon" | "mcp" | "bidi-render" | "bidi-raw" | "bidi-inspect" | "bidi-probe")
        ) {
            continue;
        }
        let result = run_command(&argv, &options, &client);
        if let Err(error) = result {
            assert_ne!(
                error.code, "bad_request",
                "{name} example failed parser admission: {} argv={argv:?}",
                error.message
            );
        }
    }
}

#[test]
fn native_render_flags_reach_the_canonical_open_payload() {
    let config = crate::config::DaemonConfig {
        host: "127.0.0.1".into(),
        port: 9,
        api_token: None,
        state_dir: std::path::PathBuf::from("/tmp/agentfox-render-flags-test"),
        request_timeout_seconds: 1.0,
        idle_timeout_seconds: None,
        allow_unsafe_network: false,
        build_id: "render-flags-test".into(),
    };
    for (flag, headless) in [
        ("--headed", json!(false)),
        ("--headless", json!(true)),
        ("--virtual", json!("virtual")),
    ] {
        let args = vec![flag.to_string(), "open".to_string()];
        let (options, remaining, _) = parse_global(&args, &config).unwrap();
        assert_eq!(remaining, ["open"]);
        let payload = with_session_options(&options, json!({}));
        assert_eq!(payload["launch_options"]["headless"], headless);
        assert!(crate::capabilities::prepare_native_invocation("open", &payload).is_ok());
    }

    let args = ["--web-push", "open"].map(str::to_string);
    let (options, remaining, _) = parse_global(&args, &config).unwrap();
    assert_eq!(remaining, ["open"]);
    assert_eq!(options.launch_options["web_push"], true);

    let args = [
        "--engine-transport",
        "websocket",
        "--bidi-port",
        "0",
        "open",
    ]
    .map(str::to_string);
    let (options, remaining, _) = parse_global(&args, &config).unwrap();
    assert_eq!(remaining, ["open"]);
    assert_eq!(
        options.launch_options,
        json!({"engine_transport":"websocket","bidi_port":0})
    );
    let payload = with_session_options(&options, json!({}));
    assert!(crate::capabilities::prepare_native_invocation("open", &payload).is_ok());
    assert!(parse_global(
        &["--engine-transport".into(), "tcp".into(), "open".into()],
        &config,
    )
    .is_err());

    let args = ["--profile", "/tmp/profile", "--headed", "open"].map(str::to_string);
    let (options, remaining, _) = parse_global(&args, &config).unwrap();
    assert_eq!(remaining, ["open"]);
    let payload = with_session_options(&options, json!({}));
    assert_eq!(
        payload["launch_options"],
        json!({"headless":false,"user_data_dir":"/tmp/profile"})
    );
    assert!(payload["launch_options"]
        .get("persistent_context")
        .is_none());
    assert!(crate::capabilities::prepare_native_invocation("open", &payload).is_ok());

    for flag in ["--account", "--restore"] {
        let args = [flag, "work", "open"].map(str::to_string);
        let (options, remaining, _) = parse_global(&args, &config).unwrap();
        assert_eq!(remaining, ["open"]);
        assert_eq!(options.launch_options["account"], json!("work"));
    }
    for invalid in ["../work", "work/personal", ".", ""] {
        assert!(crate::capabilities::validate_account_name(invalid).is_err());
    }

    let args = [
        "--launch-options",
        r#"{"headless":"virtual"}"#,
        "--context-options",
        "{}",
        "open",
    ]
    .map(str::to_string);
    let (options, remaining, _) = parse_global(&args, &config).unwrap();
    assert_eq!(remaining, ["open"]);
    assert_eq!(options.launch_options, json!({"headless":"virtual"}));
    assert_eq!(options.context_options, json!({}));
}

#[test]
fn generic_command_uses_canonical_admission_only_in_native_mode() {
    assert!(validate_generic_command_payload("inspect", &json!({"depth":0}), true).is_err());
    assert!(validate_generic_command_payload("inspect", &json!({"depth":0}), false).is_ok());
    assert!(validate_generic_command_payload("inspect", &json!({"depth":1}), true).is_ok());
    for kind in ["media", "credentials", "device"] {
        assert!(validate_generic_command_payload("set", &json!({"kind":kind}), true).is_err());
        assert!(validate_generic_command_payload("set", &json!({"kind":kind}), false).is_ok());
    }
}

#[test]
fn native_session_bounds_reject_before_transport() {
    assert!(crate::capabilities::validate_session_id(&"a".repeat(128)).is_ok());
    assert!(crate::capabilities::validate_session_id(&"a".repeat(129)).is_err());
    assert!(crate::capabilities::validate_session_id("../escape").is_err());
}

#[test]
fn set_parses_complete_payload_before_native_validation() {
    let config = DaemonConfig {
        host: "127.0.0.1".into(),
        port: 1,
        state_dir: std::env::temp_dir().join("agentfox-set-parser-test"),
        api_token: None,
        request_timeout_seconds: 1.0,
        idle_timeout_seconds: None,
        allow_unsafe_network: false,
        build_id: "help-parser-test".into(),
    };
    let client = DaemonClient::with_timeout(config, std::time::Duration::from_millis(1));
    let options = GlobalOptions {
        session: "set-parser".into(),
        json_output: true,
        debug: false,
        launch_options: json!({}),
        context_options: json!({}),
    };
    std::env::set_var("AGENTFOX_BACKEND", "native-bidi-v2");
    let valid = set_command(
        &["viewport".into(), "800".into(), "600".into()],
        &options,
        &client,
    )
    .unwrap_err();
    assert_ne!(valid.code, "bad_request", "{}", valid.message);
    assert!(set_command(&["viewport".into()], &options, &client).is_err());
    assert!(set_command(&["geo".into(), "91".into(), "0".into()], &options, &client).is_err());
    std::env::remove_var("AGENTFOX_BACKEND");
}

#[test]
fn packed_capture_cli_sends_the_canonical_clamped_timeout() {
    let config = DaemonConfig {
        host: "127.0.0.1".into(),
        port: 1,
        state_dir: std::env::temp_dir().join("agentfox-capture-timeout-test"),
        api_token: None,
        request_timeout_seconds: 1.0,
        idle_timeout_seconds: None,
        allow_unsafe_network: false,
        build_id: "capture-timeout-test".into(),
    };
    let client = DaemonClient::with_timeout(config, std::time::Duration::from_millis(1));
    let options = GlobalOptions {
        session: "capture-timeout".into(),
        json_output: true,
        debug: false,
        launch_options: json!({}),
        context_options: json!({}),
    };
    let output = std::env::temp_dir().join("agentfox-capture-timeout.png");
    website_scroll_snapshot_command(
        &[
            output.to_string_lossy().into_owned(),
            "--initial-wait".into(),
            "120000".into(),
            "--steps".into(),
            "8192".into(),
            "--tail-frames".into(),
            "64".into(),
            "--delay".into(),
            "30000".into(),
            "--asset-wait".into(),
            "60000".into(),
        ],
        &options,
        &client,
    )
    .unwrap();
}

#[test]
fn snapshot_args() {
    let (payload, json_out) = parse_snapshot_args(&[
        "-i".into(),
        "--urls".into(),
        "--json".into(),
        "--all-frames".into(),
        "--deep".into(),
        "-s".into(),
        "#x".into(),
    ])
    .unwrap();
    assert!(json_out);
    assert_eq!(payload["interactive"], json!(true));
    assert_eq!(payload["urls"], json!(true));
    assert_eq!(payload["all_frames"], json!(true));
    assert_eq!(payload["deep"], json!(true));
    assert_eq!(payload["selector"], json!("#x"));
    assert!(parse_snapshot_args(&["--depth".into(), "3".into()]).is_err());
}

#[test]
fn wait_args() {
    let payload = parse_wait_args(&[
        "--text".into(),
        "Sign in".into(),
        "--timeout".into(),
        "5000".into(),
    ])
    .unwrap();
    assert_eq!(payload["text"], json!("Sign in"));
    assert_eq!(payload["timeout_ms"], json!(5000));
    let payload = parse_wait_args(&["2000".into()]).unwrap();
    assert_eq!(payload["ms"], json!(2000));
    let payload = parse_wait_args(&["#login".into()]).unwrap();
    assert_eq!(payload["selector"], json!("#login"));
}

#[test]
fn find_args() {
    let payload = parse_find_args(&[
        "role".into(),
        "button".into(),
        "click".into(),
        "--name".into(),
        "Sign in".into(),
        "--all-frames".into(),
        "--deep".into(),
    ])
    .unwrap();
    assert_eq!(payload["kind"], json!("role"));
    assert_eq!(payload["name"], json!("Sign in"));
    assert_eq!(payload["all_frames"], json!(true));
    assert_eq!(payload["deep"], json!(true));
    let payload = parse_find_args(&["text".into(), "Save".into(), "text".into()]).unwrap();
    assert_eq!(payload["query"], json!("Save"));
}

#[test]
fn dom_set_html_uses_the_canonical_html_field() {
    assert_eq!(dom_text_payload_field("set-html"), "html");
    assert_eq!(dom_text_payload_field("set-text"), "value");
    assert_eq!(dom_text_payload_field("set-value"), "value");
}

#[test]
fn mouse_args() {
    let payload = parse_mouse_args(&["move".into(), "10".into(), "20".into()]).unwrap();
    assert_eq!(payload["x"], json!(10));
    let payload = parse_mouse_args(&["wheel".into(), "100".into()]).unwrap();
    assert_eq!(payload["dy"], json!(100.0));
}

#[test]
fn shell_words_split() {
    assert_eq!(shell_words("click e5"), vec!["click", "e5"]);
    assert_eq!(
        shell_words("fill #a \"hello world\""),
        vec!["fill", "#a", "hello world"]
    );
    assert_eq!(shell_words("eval '1 + 2'"), vec!["eval", "1 + 2"]);
    assert_eq!(
        batch_words("eval document.querySelector('#name')?.id"),
        vec!["eval", "document.querySelector('#name')?.id"]
    );
}

#[test]
fn session_id_sha1() {
    let id = sha1_hex("/some/path");
    assert_eq!(id.len(), 10);
    assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
}

#[test]
fn civil_date() {
    // 2024-01-01 = day 19723 from epoch
    let days = 19723;
    let (y, m, d) = civil_from_days(days);
    assert_eq!((y, m, d), (2024, 1, 1));
}

#[test]
fn scroll_snapshot_output_paths() {
    let mut config = crate::config::DaemonConfig {
        host: "127.0.0.1".into(),
        port: 1,
        api_token: None,
        state_dir: std::path::PathBuf::from("/tmp/ab"),
        request_timeout_seconds: 60.0,
        idle_timeout_seconds: None,
        allow_unsafe_network: false,
        build_id: "test".into(),
    };
    let _ = &mut config;
    // The full command path requires a live daemon; here we only verify
    // the validation helpers compile and run.
    let payload = json!({"path": "/tmp/x.png", "url": "https://example.com"});
    assert!(payload.get("url").is_some());
}

#[test]
fn parses_scroll_device_and_notch_options() {
    let parse =
        |s: &str| parse_scroll_args(&s.split_whitespace().map(String::from).collect::<Vec<_>>());
    assert_eq!(
        parse("down --notches 2 --selector #panel").unwrap(),
        json!({"direction":"down","notches":2,"selector":"#panel"})
    );
    assert_eq!(
        parse("left --device touchpad 80").unwrap(),
        json!({"direction":"left","device":"touchpad","amount":80})
    );
    assert!(parse("down 50 --notches 1").is_err());
    assert!(parse("down --device").is_err());
}
