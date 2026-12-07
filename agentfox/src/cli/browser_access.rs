use super::*;

pub(super) fn browser_access_command(
    command: &str,
    args: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    let mut payload = json!({});
    match command {
        "download" | "downloads" => {
            let action = args.first().map(String::as_str).unwrap_or("list");
            payload["action"] = json!(action);
            let mut positional = Vec::new();
            let mut index = usize::from(!args.is_empty());
            while index < args.len() {
                match args[index].as_str() {
                    "--include-sensitive" => payload["include_sensitive"] = json!(true),
                    "--timeout-ms" => {
                        index += 1;
                        payload["timeout_ms"] = json!(args
                            .get(index)
                            .ok_or_else(|| bad_request("--timeout-ms requires a value"))?
                            .parse::<u64>()
                            .map_err(|_| bad_request("--timeout-ms must be an integer"))?);
                    }
                    value if value.starts_with('-') => {
                        return Err(bad_request(format!("Unknown download option {value:?}")))
                    }
                    value => positional.push(value.to_string()),
                }
                index += 1;
            }
            match action {
                "start" if positional.len() == 1 => payload["path"] = json!(positional[0]),
                "get" if positional.len() == 1 => payload["navigation"] = json!(positional[0]),
                "cancel" if positional.len() == 1 => payload["download"] = json!(positional[0]),
                "wait" if positional.len() <= 1 => {
                    if let Some(navigation) = positional.first() {
                        payload["navigation"] = json!(navigation);
                    }
                }
                "status" | "list" | "clear" | "stop" | "deny" if positional.is_empty() => {}
                "start" => {
                    return Err(bad_request(
                        "download start requires exactly one private directory",
                    ))
                }
                "get" => {
                    return Err(bad_request(
                        "download get requires exactly one navigation id",
                    ))
                }
                "cancel" => {
                    return Err(bad_request(
                        "download cancel requires exactly one download id",
                    ))
                }
                "wait" => {
                    return Err(bad_request(
                        "download wait accepts at most one navigation id",
                    ))
                }
                "status" | "list" | "clear" | "stop" | "deny" => {
                    return Err(bad_request(format!(
                        "download {action} takes no positional arguments"
                    )))
                }
                _ => return Err(bad_request(format!("Unknown download action {action}"))),
            }
        }
        "clipboard" => {
            let action = args.first().map(String::as_str).unwrap_or("read");
            payload["action"] = json!(action);
            let mut positional = Vec::new();
            for value in args.iter().skip(usize::from(!args.is_empty())) {
                if value == "--include-sensitive" {
                    payload["include_sensitive"] = json!(true);
                } else if value.starts_with('-') {
                    return Err(bad_request(format!("Unknown clipboard option {value:?}")));
                } else {
                    positional.push(value);
                }
            }
            match action {
                "write" if positional.len() == 1 => payload["value"] = json!(positional[0]),
                "read" | "clear" if positional.is_empty() => {}
                "write" => {
                    return Err(bad_request(
                        "clipboard write requires exactly one text value",
                    ))
                }
                "read" | "clear" => {
                    return Err(bad_request(format!(
                        "clipboard {action} takes no text value"
                    )))
                }
                _ => return Err(bad_request("clipboard supports read, write, or clear")),
            }
        }
        "permissions" => {
            let action = args.first().map(String::as_str).unwrap_or("list");
            payload["action"] = json!(action);
            match action {
                "set" if (3..=4).contains(&args.len()) => {
                    payload["name"] = json!(args[1]);
                    payload["state"] = json!(args[2]);
                    if let Some(origin) = args.get(3) {
                        payload["origin"] = json!(origin);
                    }
                }
                "reset" if (2..=3).contains(&args.len()) => {
                    payload["name"] = json!(args[1]);
                    if let Some(origin) = args.get(2) {
                        payload["origin"] = json!(origin);
                    }
                }
                "list" | "reset-all" if args.len() <= 2 => {
                    if let Some(origin) = args.get(1) {
                        payload["origin"] = json!(origin);
                    }
                }
                "set" => {
                    return Err(bad_request(
                        "permissions set requires <name> <state> [origin]",
                    ))
                }
                "reset" => return Err(bad_request("permissions reset requires <name> [origin]")),
                "list" | "reset-all" => {
                    return Err(bad_request(format!(
                        "permissions {action} accepts at most one origin"
                    )))
                }
                _ => return Err(bad_request(format!("Unknown permissions action {action}"))),
            }
        }
        "browsing-data" => {
            if args.first().map(String::as_str) != Some("clear") || args.len() != 3 {
                return Err(bad_request(
                    "browsing-data clear requires exactly <origin> <type[,type...]>",
                ));
            }
            payload["action"] = json!("clear");
            payload["origin"] = json!(args[1]);
            payload["types"] = json!(args[2]
                .split(',')
                .filter(|value| !value.is_empty())
                .collect::<Vec<_>>());
        }
        _ => unreachable!(),
    }
    validate_generic_command_payload(command, &payload, native_backend_selected())?;
    execute_and_format(client, options, command, &payload, Some("get"))
}

pub(super) fn inspect_command(
    args: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    let mut payload = json!({});
    let mut index = usize::from(
        args.first()
            .is_some_and(|value| value == "all" || value == "dom"),
    );
    while index < args.len() {
        match args[index].as_str() {
            "--all-frames" => payload["all_frames"] = json!(true),
            "--continuation" => {
                index += 1;
                payload["continuation"] = json!(args
                    .get(index)
                    .ok_or_else(|| bad_request("--continuation requires a value"))?);
            }
            "--include-sensitive" => payload["include_sensitive"] = json!(true),
            "--max-nodes" | "--depth" => {
                let flag = args[index].clone();
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| bad_request(format!("{flag} requires a value")))?
                    .parse::<u64>()
                    .map_err(|_| bad_request(format!("{flag} must be an integer")))?;
                payload[if flag == "--max-nodes" {
                    "max_nodes"
                } else {
                    "depth"
                }] = json!(value);
            }
            flag => return Err(bad_request(format!("Unknown inspect option {flag}"))),
        }
        index += 1;
    }
    execute_and_format(client, options, "inspect", &payload, Some("get"))
}

pub(super) fn dom_text_payload_field(action: &str) -> &'static str {
    if action == "set-html" {
        "html"
    } else {
        "value"
    }
}

pub(super) fn dom_command(
    args: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    if args.len() < 2 {
        return Err(bad_request("dom requires <action> <target>"));
    }
    let mut payload = json!({"action": args[0], "target": args[1]});
    match args[0].as_str() {
        "get" => {
            if let Some(property) = args.get(2) {
                payload["property"] = json!(property);
            }
        }
        "set-attribute" => {
            if args.len() < 4 {
                return Err(bad_request(
                    "dom set-attribute requires <target> <name> <value>",
                ));
            }
            payload["name"] = json!(args[2]);
            payload["value"] = json!(args[3]);
        }
        "remove-attribute" => {
            let name = args
                .get(2)
                .ok_or_else(|| bad_request("dom remove-attribute requires <target> <name>"))?;
            payload["name"] = json!(name);
        }
        "set-text" | "set-html" | "set-value" => {
            let value = args
                .get(2)
                .ok_or_else(|| bad_request(format!("dom {} requires <target> <value>", args[0])))?;
            payload[dom_text_payload_field(&args[0])] = json!(value);
        }
        "query" => {
            payload["selector"] = json!(args
                .get(2)
                .ok_or_else(|| bad_request("dom query requires <target> <selector>"))?)
        }
        "follow" => {
            payload["relation"] = json!(args
                .get(2)
                .ok_or_else(|| bad_request("dom follow requires <target> <relation>"))?)
        }
        "set-property" => {
            if args.len() < 4 {
                return Err(bad_request(
                    "dom set-property requires <target> <name> <json-value>",
                ));
            }
            payload["name"] = json!(args[2]);
            payload["value"] = serde_json::from_str(&args[3])
                .map_err(|_| bad_request("DOM property value must be JSON"))?;
        }
        "set-style" => {
            if args.len() < 4 {
                return Err(bad_request(
                    "dom set-style requires <target> <name> <value>",
                ));
            }
            payload["name"] = json!(args[2]);
            payload["value"] = json!(args[3]);
        }
        "class" => {
            if args.len() < 4 {
                return Err(bad_request(
                    "dom class requires <target> <add|remove|toggle> <name>",
                ));
            }
            payload["operation"] = json!(args[2]);
            payload["name"] = json!(args[3]);
        }
        "insert" => {
            if args.len() < 4 {
                return Err(bad_request(
                    "dom insert requires <target> <position> <html>",
                ));
            }
            payload["position"] = json!(args[2]);
            payload["html"] = json!(args[3]);
        }
        "move" | "clone" => {
            payload["destination"] = json!(args.get(2).ok_or_else(|| bad_request(
                "dom move/clone requires <target> <destination> [position]"
            ))?);
            if let Some(position) = args.get(3) {
                payload["position"] = json!(position);
            }
        }
        "replace" => {
            payload["html"] = json!(args
                .get(2)
                .ok_or_else(|| bad_request("dom replace requires <target> <html>"))?);
        }
        "adopt-style" => {
            payload["css"] = json!(args
                .get(2)
                .ok_or_else(|| bad_request("dom adopt-style requires <target> <css>"))?)
        }
        "call" => {
            let method = args
                .get(2)
                .ok_or_else(|| bad_request("dom call requires <target> <method> [json-args]"))?;
            payload["method"] = json!(method);
            if let Some(values) = args.get(3) {
                payload["args"] = serde_json::from_str(values)
                    .map_err(|_| bad_request("DOM call args must be JSON"))?;
            }
        }
        "dispatch" => {
            let event = args.get(2).ok_or_else(|| {
                bad_request("dom dispatch requires <target> <event> [json-detail]")
            })?;
            payload["event"] = json!(event);
            if let Some(detail) = args.get(3) {
                payload["detail"] = serde_json::from_str(detail)
                    .map_err(|_| bad_request("DOM event detail must be JSON"))?;
            }
        }
        "remove" => {}
        action => return Err(bad_request(format!("Unknown dom action {action}"))),
    }
    execute_and_format(client, options, "dom", &payload, Some("get"))
}

pub(super) fn runtime_command(
    args: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    let action = args.first().map(String::as_str).unwrap_or("list");
    let mut payload = json!({"action":action});
    match action {
        "list" => {}
        "eval" | "evaluate" => {
            payload["action"] = json!("evaluate");
            payload["expression"] = json!(args
                .get(1)
                .ok_or_else(|| bad_request("runtime eval requires <expression>"))?);
        }
        "call" => {
            payload["function"] = json!(args
                .get(1)
                .ok_or_else(|| bad_request("runtime call requires <function> [json-args]"))?);
            if let Some(value) = args.get(2).filter(|value| !value.starts_with('-')) {
                payload["args"] = serde_json::from_str(value)
                    .map_err(|_| bad_request("runtime call arguments must be a JSON array"))?;
            }
        }
        "disown" => {
            payload["handles"] = serde_json::from_str(
                args.get(1)
                    .ok_or_else(|| bad_request("runtime disown requires <json-handles>"))?,
            )
            .map_err(|_| bad_request("runtime handles must be a JSON array"))?;
        }
        _ => return Err(bad_request(format!("Unknown runtime action {action}"))),
    }
    for (flag, key) in [
        ("--realm", "realm"),
        ("--context", "context"),
        ("--type", "type"),
    ] {
        if let Some(value) = flag_value(args, flag)? {
            payload[key] = json!(value);
        }
    }
    if let Some(value) = flag_value(args, "--limit")? {
        payload["limit"] = json!(value
            .parse::<u64>()
            .map_err(|_| bad_request("--limit must be an integer"))?);
    }
    if args.iter().any(|value| value == "--root") {
        payload["ownership"] = json!("root");
    }
    if args.iter().any(|value| value == "--no-await") {
        payload["await_promise"] = json!(false);
    }
    if args.iter().any(|value| value == "--include-sensitive") {
        payload["include_sensitive"] = json!(true);
    }
    execute_and_format(client, options, "runtime", &payload, Some("get"))
}

pub(super) fn journal_command(
    command: &str,
    args: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    let action = args.first().cloned().unwrap_or_else(|| {
        if command == "network" {
            "status".into()
        } else {
            "list".into()
        }
    });
    let mut payload = json!({"action": action});
    let mut index = 1;
    if command == "network"
        && matches!(
            action.as_str(),
            "intercept"
                | "remove-intercept"
                | "continue"
                | "continue-response"
                | "respond"
                | "fail"
                | "auth"
                | "cache"
                | "http-send"
                | "http-replay"
                | "websocket-send"
                | "websocket-inject"
                | "eventsource-inject"
                | "shape"
        )
    {
        let object = args
            .get(1)
            .map(|value| {
                serde_json::from_str::<Value>(value)
                    .map_err(|_| bad_request("network control expects one JSON object"))
            })
            .transpose()?
            .unwrap_or_else(|| json!({}));
        let object = object
            .as_object()
            .ok_or_else(|| bad_request("network control expects one JSON object"))?;
        for (key, value) in object {
            payload[key] = value.clone();
        }
        return execute_and_format(client, options, command, &payload, Some("get"));
    }
    if action == "get" {
        let request = args
            .get(1)
            .ok_or_else(|| bad_request("network get requires <request-id>"))?;
        payload["request"] = json!(request);
        index = 2;
    } else if action == "export" {
        let path = args
            .get(1)
            .ok_or_else(|| bad_request(format!("{command} export requires <path>")))?;
        payload["path"] = json!(path);
        index = 2;
    }
    while index < args.len() {
        let flag = args[index].as_str();
        if command != "network"
            && matches!(
                flag,
                "--capture-bodies"
                    | "--no-capture-bodies"
                    | "--no-streams"
                    | "--no-retain-bodies"
                    | "--include-bodies"
                    | "--no-bodies"
                    | "--failed"
                    | "--frame-context"
                    | "--filter-url"
                    | "--filter-method"
                    | "--filter-status"
                    | "--filter-event"
                    | "--max-body-bytes"
                    | "--max-stream-payload-bytes"
                    | "--stream-limit"
                    | "--stream-offset"
            )
        {
            return Err(bad_request(format!("{flag} is only valid for network")));
        }
        match flag {
            "--capture-bodies" => payload["capture_bodies"] = json!(true),
            "--no-capture-bodies" => payload["capture_bodies"] = json!(false),
            "--no-streams" => payload["capture_streams"] = json!(false),
            "--no-retain-bodies" => payload["retain_bodies"] = json!(false),
            "--include-bodies" => payload["include_bodies"] = json!(true),
            "--no-bodies" => payload["include_bodies"] = json!(false),
            "--include-sensitive" => payload["include_sensitive"] = json!(true),
            "--errors-only" => payload["errors_only"] = json!(true),
            "--failed" => payload["failed"] = json!(true),
            "--context"
            | "--frame-context"
            | "--filter-url"
            | "--filter-method"
            | "--filter-status"
            | "--filter-event"
            | "--level"
            | "--realm"
            | "--worker-type"
            | "--navigation-epoch"
            | "--max-entries"
            | "--max-body-bytes"
            | "--max-stream-payload-bytes"
            | "--limit"
            | "--offset"
            | "--stream-limit"
            | "--stream-offset" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| bad_request(format!("{flag} requires a value")))?;
                match flag {
                    "--context" => payload["context"] = json!(value),
                    "--frame-context" => payload["frame_context"] = json!(value),
                    "--filter-url" => payload["filter_url"] = json!(value),
                    "--filter-method" => payload["filter_method"] = json!(value),
                    "--filter-event" => payload["filter_event"] = json!(value),
                    "--filter-status" => {
                        payload["filter_status"] = json!(value
                            .parse::<u64>()
                            .map_err(|_| bad_request("--filter-status must be an integer"))?)
                    }
                    "--level" => payload["level"] = json!(value),
                    "--realm" => payload["realm"] = json!(value),
                    "--worker-type" => payload["worker_type"] = json!(value),
                    "--navigation-epoch" => {
                        payload["navigation_epoch"] = json!(value
                            .parse::<u64>()
                            .map_err(|_| bad_request("--navigation-epoch must be an integer"))?)
                    }
                    "--max-entries" => {
                        payload["max_entries"] = json!(value
                            .parse::<u64>()
                            .map_err(|_| bad_request("--max-entries must be an integer"))?)
                    }
                    "--max-body-bytes" => {
                        payload["max_body_bytes"] = json!(value
                            .parse::<u64>()
                            .map_err(|_| bad_request("--max-body-bytes must be an integer"))?)
                    }
                    "--max-stream-payload-bytes" => {
                        payload["max_stream_payload_bytes"] = json!(value.parse::<u64>().map_err(
                            |_| bad_request("--max-stream-payload-bytes must be an integer")
                        )?)
                    }
                    "--limit" => {
                        payload["limit"] = json!(value
                            .parse::<u64>()
                            .map_err(|_| bad_request("--limit must be an integer"))?)
                    }
                    "--offset" => {
                        payload["offset"] = json!(value
                            .parse::<u64>()
                            .map_err(|_| bad_request("--offset must be an integer"))?)
                    }
                    "--stream-limit" => {
                        payload["stream_limit"] = json!(value
                            .parse::<u64>()
                            .map_err(|_| bad_request("--stream-limit must be an integer"))?)
                    }
                    "--stream-offset" => {
                        payload["stream_offset"] = json!(value
                            .parse::<u64>()
                            .map_err(|_| bad_request("--stream-offset must be an integer"))?)
                    }
                    _ => unreachable!(),
                }
                index += 1;
            }
            _ => return Err(bad_request(format!("Unknown {command} option {flag}"))),
        }
        index += 1;
    }
    execute_and_format(client, options, command, &payload, Some("get"))
}
