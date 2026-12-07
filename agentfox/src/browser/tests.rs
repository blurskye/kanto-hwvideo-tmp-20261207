use super::*;

#[tokio::test]
async fn close_reaps_browser_when_release_actions_never_replies() {
    let registry = BrowserSessionRegistry::with_scripted_session_for_test(
        std::env::temp_dir(),
        "stuck-release",
        ScriptedBidi::new([]),
    )
    .await;
    let session = registry.local_session_for_test("stuck-release").await;
    let pid = registry.test_child_id("stuck-release").await.unwrap();
    let mut state = session.state.lock().await;
    for index in 0..8 {
        state
            .pages
            .insert(format!("tab-{index}"), PageInputState::default());
    }
    drop(state);

    let error = tokio::time::timeout(
        Duration::from_secs(15),
        registry.close_session("stuck-release"),
    )
    .await
    .expect("close exceeded the 5s preparation and 7s browser shutdown budgets")
    .expect_err("the unresponsive browser sentinel should have been killed");
    assert!(error.message.contains("SIGKILL"), "{error:?}");
    assert!(
        !Path::new(&format!("/proc/{pid}")).exists(),
        "browser was not reaped"
    );

    use std::io::Read;
    let mut commands = &session._test_pipe_peers.as_ref().unwrap().1;
    commands.set_nonblocking(true).unwrap();
    let mut bytes = Vec::new();
    if let Err(error) = commands.read_to_end(&mut bytes) {
        assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
    }
    let methods: Vec<_> = bytes
        .split(|byte| *byte == 0)
        .filter(|frame| !frame.is_empty())
        .map(|frame| {
            serde_json::from_slice::<Value>(frame).unwrap()["method"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(
        methods.last().map(String::as_str),
        Some("browser.close"),
        "{methods:?}"
    );
    assert!(
        methods.contains(&"input.releaseActions".to_owned()),
        "{methods:?}"
    );
    assert!(
        methods.len() < 10,
        "close budget should cut the release loop short: {methods:?}"
    );
}

#[test]
fn lifecycle_policy_is_complete_and_bounded() {
    for command in ["network", "console", "download", "downloads"] {
        for action in ["start", "stop", "clear"] {
            assert!(command_must_complete(command, &json!({"action":action})));
        }
    }
    assert!(command_must_complete("errors", &json!({"action":"clear"})));
    assert!(!command_must_complete("errors", &json!({"action":"list"})));
    assert!(!command_must_complete(
        "network",
        &json!({"action":"status"})
    ));
    assert_eq!(MAX_LIFECYCLE_TASKS, 64);
    assert_eq!(MAX_SESSIONS, 32);
    assert_eq!(MAX_SESSIONS_PER_OWNER, 8);
}

#[test]
fn network_body_collection_skips_pending_records_and_stops_after_timeout() {
    assert!(!network_record_complete(&json!({
        "events": ["network.beforeRequestSent", "network.responseStarted"]
    })));
    assert!(network_record_complete(&json!({
        "events": ["network.responseCompleted"]
    })));
    assert!(network_record_complete(&json!({
        "events": ["network.fetchError"]
    })));
    assert!(network_body_collection_timed_out(&json!({
        "metadata": {"request": {"error": "BiDi network.getData timed out"}}
    })));
    assert!(!network_body_collection_timed_out(&json!({
        "metadata": {"request": {"error": "body unavailable"}}
    })));
}

#[test]
fn cookie_domain_filter_is_suffix_aware_and_netscape_export_is_curl_ready() {
    assert!(storage::cookie_domain_matches(
        &json!({"domain":"manager.infomaniak.com"}),
        "infomaniak.com"
    ));
    assert!(storage::cookie_domain_matches(
        &json!({"domain":".infomaniak.com"}),
        "infomaniak.com"
    ));
    assert!(!storage::cookie_domain_matches(
        &json!({"domain":"notinfomaniak.com"}),
        "infomaniak.com"
    ));
    let jar = storage::netscape_cookie_jar(&[json!({
        "domain":".example.com",
        "path":"/",
        "name":"session",
        "value":"secret",
        "secure":true,
        "httpOnly":true,
        "expiry":123
    })])
    .unwrap();
    let jar = String::from_utf8(jar).unwrap();
    assert!(jar.starts_with("# Netscape HTTP Cookie File"));
    assert!(jar.contains("#HttpOnly_.example.com\tTRUE\t/\tTRUE\t123\tsession\tsecret"));
}

#[test]
fn decodes_remote_values() {
    assert_eq!(
        remote_to_json(&json!({
            "type": "object",
            "value": [
                ["answer", {"type": "number", "value": 42}],
                ["items", {"type": "array", "value": [
                    {"type": "string", "value": "a"},
                    {"type": "null"}
                ]}]
            ]
        })),
        json!({"answer": 42, "items": ["a", null]})
    );
}

#[test]
fn flattens_frame_contexts_with_parent_and_top() {
    let mut flat = Vec::new();
    flatten_contexts(
        &[json!({
            "context": "top",
            "url": "https://top.test/",
            "children": [{
                "context": "child",
                "url": "https://child.test/",
                "children": [{"context": "nested", "url": "https://nested.test/"}],
            }],
        })],
        None,
        None,
        &mut flat,
    )
    .unwrap();
    assert_eq!(flat.len(), 3);
    assert_eq!(flat[0].parent, None);
    assert_eq!(flat[1].parent.as_deref(), Some("top"));
    assert_eq!(flat[2].parent.as_deref(), Some("child"));
    assert!(flat.iter().all(|context| context.top == "top"));
}

#[test]
fn integral_json_floats_convert_without_saturating() {
    assert_eq!(json_i64(&json!(1.0)), Some(1));
    assert_eq!(json_u64(&json!(1.0)), Some(1));
    assert_eq!(json_i64(&json!(1.5)), None);
    assert_eq!(json_u64(&json!(-1.0)), None);
    assert_eq!(json_i64(&json!(1e100)), None);
    assert_eq!(json_u64(&json!(1e100)), None);
}

#[test]
fn tab_resolution_prefers_id_then_label_then_deterministic_index() {
    let state = BrowserState {
        browser: None,
        scripted_bidi: None,
        active_context: "ctx-b".into(),
        active_frame: None,
        context_parent: HashMap::new(),
        context_top: HashMap::new(),
        context_frame_index: HashMap::new(),
        discarded_tabs: BTreeMap::new(),
        labels: HashMap::from([
            ("ctx-a".into(), "0".into()),
            ("ctx-b".into(), "named".into()),
        ]),
        pages: HashMap::new(),
        prompts: HashMap::new(),
        network: HashMap::new(),
        network_shaping: HashMap::new(),
        console: HashMap::new(),
        downloads: HashMap::new(),
        entropy: Entropy(1),
    };
    let contexts = vec![json!({"context":"ctx-a"}), json!({"context":"ctx-b"})];
    assert_eq!(
        state.resolve_tab("ctx-b", &contexts).as_deref(),
        Some("ctx-b")
    );
    assert_eq!(
        state.resolve_tab("named", &contexts).as_deref(),
        Some("ctx-b")
    );
    assert_eq!(state.resolve_tab("0", &contexts).as_deref(), Some("ctx-a"));
    assert_eq!(state.resolve_tab("1", &contexts).as_deref(), Some("ctx-b"));
    assert_eq!(state.resolve_tab("2", &contexts), None);
}

#[tokio::test]
async fn cancelled_discard_is_recoverable_and_restore_keeps_tab_identity_but_not_refs() {
    let tree = || {
        (
            "browsingContext.getTree",
            Ok(json!({"contexts":[
                {"context":"top","url":"about:blank"},
                {"context":"background","url":"https://example.com","children":[{"context":"frame"}]}
            ]})),
        )
    };
    let (script, started, release) = ScriptedBidi::blocking(
        [
            tree(),
            tree(),
            ("session.unsubscribe", Ok(json!({}))),
            (
                "agentfox:resource.discard",
                Ok(json!({"context":"background","resource":"handle","discarded":true})),
            ),
            (
                "agentfox:resource.status",
                Ok(json!({"context":null,"resource":"handle","discarded":true})),
            ),
            ("input.releaseActions", Ok(json!({}))),
            (
                "agentfox:resource.restore",
                Ok(
                    json!({"context":"background","previousContext":"background","resource":"handle","discarded":false}),
                ),
            ),
            (
                "agentfox:resource.status",
                Err(r#"BiDi agentfox:resource.status: {"error":"no such handle"}"#),
            ),
            tree(),
            ("input.releaseActions", Ok(json!({}))),
            ("browsingContext.close", Ok(json!({}))),
            (
                "browsingContext.getTree",
                Ok(json!({"contexts":[{"context":"top"}]})),
            ),
        ],
        "agentfox:resource.discard",
    );
    let registry = Arc::new(
        BrowserSessionRegistry::with_scripted_session_for_test(
            std::env::temp_dir().join("agentfox-discard-restore"),
            "tab-resource",
            script.clone(),
        )
        .await,
    );
    let session = registry.local_session_for_test("tab-resource").await;
    {
        let mut state = session.state.lock().await;
        state.labels.insert("background".into(), "worker".into());
        for id in ["background", "frame"] {
            state.pages.entry(id.into()).or_default().refs.insert(
                "e1".into(),
                ElementRef {
                    selector: "#old".into(),
                    shared_id: Some("old-node".into()),
                    fp: "old".into(),
                },
            );
        }
        state.console.insert(
            "background".into(),
            ConsoleCapture {
                subscription: Some("old-sub".into()),
                unknown_subscription: false,
                worker: false,
                journal: false,
                poisoned: None,
            },
        );
    }
    let caller = tokio::spawn({
        let registry = registry.clone();
        async move {
            registry
                .execute(
                    "tab-resource",
                    "tab-resource",
                    &json!({"action":"discard","target":"worker"}),
                )
                .await
        }
    });
    tokio::time::timeout(Duration::from_secs(2), started.notified())
        .await
        .unwrap();
    caller.abort();
    assert!(caller.await.unwrap_err().is_cancelled());
    release.notify_one();

    // The detached mutation holds the state lock and publishes the handle
    // before recovery can read it.
    let mut state = session.state.lock().await;
    let discarded = state
        .tab_resource(&json!({"action":"list-discarded"}))
        .await
        .unwrap();
    assert_eq!(
        discarded["discarded"],
        json!([{"resource":"handle","previousContext":"background","label":"worker"}])
    );
    assert_eq!(state.active_context, "top");
    assert!(!state.labels.contains_key("background"));
    assert!(!state.pages.contains_key("background"));
    assert!(!state.pages.contains_key("frame"));
    assert!(!state.console.contains_key("background"));
    assert_eq!(
        state
            .tab_resource(&json!({"action":"status","resource":"handle"}))
            .await
            .unwrap()["discarded"],
        true
    );

    let restored = state
        .tab_resource(&json!({"action":"restore","resource":"handle"}))
        .await
        .unwrap();
    assert_eq!(restored["context"], restored["previousContext"]);
    assert_eq!(state.active_context, "background");
    assert!(state.active_frame.is_none());
    assert_eq!(state.labels["background"], "worker");
    assert!(!state.pages.contains_key("background"));
    assert!(state.discarded_tabs.is_empty());
    assert_eq!(
        state
            .tab_resource(&json!({"action":"restore","resource":"handle"}))
            .await
            .unwrap_err()
            .code,
        "not_found"
    );

    state.discarded_tabs.insert(
        "gone".into(),
        DiscardedTab {
            context: "gone".into(),
            label: None,
        },
    );
    assert_eq!(
        state
            .tab_resource(&json!({"action":"status","resource":"gone"}))
            .await
            .unwrap_err()
            .code,
        "not_found"
    );
    state.discarded_tabs.insert(
        "stale".into(),
        DiscardedTab {
            context: "background".into(),
            label: None,
        },
    );
    state.close_tab(&json!({"target":"worker"})).await.unwrap();
    assert!(state.discarded_tabs.is_empty());
    assert!(!state.labels.contains_key("background"));
    assert_eq!(state.active_context, "top");
    script.assert_finished();
}

#[test]
fn every_canonical_set_kind_has_a_native_handler_plan() {
    let kinds = crate::capabilities::native_enum_values("set", "kind").unwrap();
    for kind in kinds {
        assert!(plan_set(&json!({"kind":kind})).is_ok(), "{kind}");
    }
    for kind in ["media", "credentials", "device"] {
        assert!(plan_set(&json!({"kind":kind})).is_err(), "{kind}");
    }
}

#[test]
fn dom_text_actions_map_to_canonical_payload_fields() {
    assert_eq!(dom_text_field("set-html"), Some("html"));
    assert_eq!(dom_text_field("set-text"), Some("value"));
    assert_eq!(dom_text_field("set-value"), Some("value"));
    assert_eq!(dom_text_field("get"), None);
}

#[test]
fn builds_bounded_non_linear_pointer_paths_and_key_chords() {
    let actions = Entropy(1).pointer_moves(
        (10, 10),
        (300, 180),
        Some(Duration::from_millis(250)),
        Some((320, 200)),
    );
    let moves: Vec<_> = actions
        .iter()
        .filter(|action| action["type"] == "pointerMove")
        .collect();
    assert!(moves.len() >= 9);
    let pauses: Vec<_> = actions
        .iter()
        .filter(|action| action["type"] == "pause")
        .map(|action| action["duration"].as_u64().unwrap())
        .collect();
    assert!(pauses.iter().sum::<u64>() <= 250);
    assert!(pauses.iter().all(|&pause| pause == 8), "{pauses:?}");
    assert_eq!(moves.len(), pauses.len());
    let long = Entropy(1).pointer_moves((1, 10), (1900, 20), Some(Duration::from_secs(1)), None);
    assert!(long.len() / 2 > 24, "long path was artificially capped");
    assert!(moves
        .iter()
        .any(|action| action["x"].as_i64().unwrap() > 300));
    assert_eq!(moves.last().unwrap()["x"], 300);
    assert_eq!(moves.last().unwrap()["y"], 180);
    assert!(moves.iter().all(|action| {
        action["x"].as_i64().is_some_and(|x| (0..320).contains(&x))
            && action["y"].as_i64().is_some_and(|y| (0..200).contains(&y))
    }));
    let first = &moves[0];
    let middle = &moves[moves.len() / 2];
    let cross = (middle["x"].as_i64().unwrap() - first["x"].as_i64().unwrap())
        * (180 - first["y"].as_i64().unwrap())
        - (middle["y"].as_i64().unwrap() - first["y"].as_i64().unwrap())
            * (300 - first["x"].as_i64().unwrap());
    assert_ne!(cross, 0);
    assert_eq!(key_chord("Control+A").unwrap().len(), 4);
    assert_eq!(webdriver_key("Enter"), "\u{E007}");
}

#[test]
fn parses_humanize_limits_and_builds_instant_input() {
    for value in ["0", "0.0", "00", " false ", "OFF"] {
        assert_eq!(parse_humanize_limit(value).unwrap(), None);
    }
    for value in ["", "  ", "on", "TRUE"] {
        assert_eq!(
            parse_humanize_limit(value).unwrap(),
            Some(Duration::from_millis(1500))
        );
    }
    assert_eq!(
        parse_humanize_limit("42").unwrap(),
        Some(Duration::from_secs(3))
    );
    for invalid in ["-1", "NaN", "inf", "fast"] {
        assert!(parse_humanize_limit(invalid).is_err());
    }
    let off = parse_humanize_limit("0").unwrap();
    let mut entropy = Entropy(19);
    assert_eq!(
        entropy.pointer_moves((30, 40), (50, 60), off, None),
        vec![json!({"type":"pointerMove","duration":0,"origin":"viewport","x":50,"y":60})]
    );
    assert_eq!(
        entropy.type_actions("é", false, None, off).unwrap(),
        key_tap("é")
    );
}

#[test]
fn type_action_bounds_use_unicode_scalars_and_budgeted_delays() {
    let mut entropy = Entropy(22);
    assert_eq!(
        entropy
            .type_actions(&"é".repeat(10_000), true, None, None)
            .unwrap()
            .len(),
        20_006
    );
    assert!(entropy
        .type_actions(&"é".repeat(10_001), false, None, None)
        .is_err());
    let actions = entropy
        .type_actions(
            "seeded key timing",
            false,
            None,
            Some(Duration::from_millis(400)),
        )
        .unwrap();
    let delays: Vec<_> = actions
        .iter()
        .filter_map(|action| action["duration"].as_u64())
        .collect();
    assert!(delays.iter().sum::<u64>() <= 400);
    assert!(delays.windows(2).any(|pair| pair[0] != pair[1]));
}

#[test]
fn wheel_ticks_preserve_requested_delta_and_instant_mode() {
    let limit = Some(Duration::from_millis(160));
    let actions = Entropy(7).wheel_ticks((31, 44), (-37, 710), limit);
    let instant = Entropy(7).wheel_ticks((31, 44), (-37, 710), None);
    assert_eq!(instant.len(), 1);
    assert_eq!(actions, Entropy(7).wheel_ticks((31, 44), (-37, 710), limit));
    assert!(
        actions
            .iter()
            .filter(|action| action["type"] == "scroll")
            .count()
            > 1
    );
    assert_eq!(
        actions
            .iter()
            .filter_map(|action| action["deltaX"].as_i64())
            .sum::<i64>(),
        -37
    );
    assert_eq!(
        actions
            .iter()
            .filter_map(|action| action["deltaY"].as_i64())
            .sum::<i64>(),
        710
    );
    assert!(
        actions
            .iter()
            .filter_map(|action| action["duration"].as_u64())
            .sum::<u64>()
            <= 160
    );
}

#[test]
fn internal_script_target_is_always_a_named_context_sandbox() {
    assert_eq!(
        internal_target("ctx"),
        json!({"context":"ctx","sandbox":"agentfox"})
    );
}

#[test]
fn remote_owners_get_separate_profiles_and_scoped_artifacts() {
    let root = std::env::temp_dir().join(format!("agentfox-owner-test-{}", uuid4()));
    prepare_private_directory(&root).unwrap();
    let first = profile_for_payload(&root, "oauth-first", "shared", &json!({})).unwrap();
    let second = profile_for_payload(&root, "oauth-second", "shared", &json!({})).unwrap();
    assert_ne!(first, second);
    assert!(first.starts_with(root.join("users/oauth-first/sessions")));
    assert!(second.starts_with(root.join("users/oauth-second/sessions")));
    assert!(profile_for_payload(
        &root,
        "oauth-first",
        "shared",
        &json!({"launch_options":{"user_data_dir":"/tmp/escape"}}),
    )
    .is_err());
    assert_eq!(
        profile_for_payload(
            &root,
            LOCAL_SESSION_OWNER,
            "shared",
            &json!({"launch_options":{"user_data_dir":"/tmp/local-profile"}}),
        )
        .unwrap(),
        PathBuf::from("/tmp/local-profile")
    );

    let mut screenshot = PreparedNativeInvocation {
        route: NativeRoute::Screenshot,
        payload: json!({"path":"reports/shot.png"}),
    };
    scope_remote_invocation(&root, "oauth-first", "screenshot", &mut screenshot).unwrap();
    assert_eq!(
        screenshot.payload["path"],
        json!(root.join("users/oauth-first/artifacts/reports/shot.png"))
    );

    let mut escape = PreparedNativeInvocation {
        route: NativeRoute::Pdf,
        payload: json!({"path":"../other.pdf"}),
    };
    assert!(scope_remote_invocation(&root, "oauth-first", "pdf", &mut escape).is_err());
    let mut raw = PreparedNativeInvocation {
        route: NativeRoute::RawBidi,
        payload: json!({"method":"session.status","params":{}}),
    };
    assert!(scope_remote_invocation(&root, "oauth-first", "raw-bidi", &mut raw).is_err());
    let mut file_url = PreparedNativeInvocation {
        route: NativeRoute::Session,
        payload: json!({"url":"file:///etc/passwd"}),
    };
    assert!(scope_remote_invocation(&root, "oauth-first", "open", &mut file_url).is_err());
    let mut vpn = crate::capabilities::prepare_native_invocation(
        "session",
        &json!({"action":"open","launch_options":{"vpn":"wireguard:/home/local/private.conf"}}),
    )
    .unwrap();
    assert!(scope_remote_invocation(&root, "oauth-first", "session", &mut vpn).is_err());
    assert!(scope_remote_invocation(&root, LOCAL_SESSION_OWNER, "session", &mut vpn).is_ok());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn native_scroll_notches_and_feedback_are_bounded() {
    let limit = Some(Duration::from_millis(104));
    let actions = Entropy(7).wheel_notches((31, 44), (0, -1), 3, limit);
    assert_eq!(actions.len(), 5);
    for (index, action) in actions.iter().enumerate() {
        if index % 2 == 0 {
            assert_eq!(
                *action,
                json!({
                    "type":"scroll","origin":"viewport","x":31,"y":44,
                    "deltaX":0,"deltaY":-1,"duration":0,"agentfox:device":"mouse"
                })
            );
        } else {
            assert!((32..=52).contains(&action["duration"].as_u64().unwrap()));
        }
    }
    assert_eq!(Entropy(1).wheel_notches((0, 0), (1, 0), 2, None).len(), 2);
    assert_eq!(interaction::next_notch_batch(440.0, 60.0, 1), 7);
    assert_eq!(interaction::next_notch_batch(20.0, 180.0, 3), 0);
    assert_eq!(interaction::next_notch_batch(-20.0, 60.0, 1), 0);
    assert_eq!(interaction::next_notch_batch(100.0, 0.0, 1), 0);
}
