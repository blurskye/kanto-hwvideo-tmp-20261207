use super::*;

pub(super) fn screenshot_command(
    args: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    if args.iter().any(|a| a == "--annotate") {
        return Err(unsupported(
            "Annotated screenshots are not implemented; use snapshot -i plus screenshot instead.",
        ));
    }
    let mut payload = json!({});
    let mut positional: Vec<String> = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--full" => payload["full"] = json!(true),
            "--screenshot-format" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| bad_request("--screenshot-format requires a value"))?;
                payload["format"] = json!(value);
            }
            "--screenshot-quality" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| bad_request("--screenshot-quality requires a value"))?;
                payload["quality"] = json!(value
                    .parse::<i64>()
                    .map_err(|_| bad_request("--screenshot-quality must be an integer"))?);
            }
            "--screenshot-dir" => {
                return Err(unsupported(
                    "--screenshot-dir is not supported; pass the full output path",
                ));
            }
            "--selector" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| bad_request("--selector requires a value"))?;
                payload["selector"] = json!(value);
            }
            other if other.starts_with('-') => {
                return Err(bad_request(format!("Unknown screenshot option {other}")))
            }
            other => positional.push(other.to_string()),
        }
        index += 1;
    }
    if positional.len() > 1 {
        return Err(bad_request("screenshot accepts at most one output path"));
    }
    if let Some(path) = positional.first() {
        payload["path"] = json!(PathBuf::from(path));
    }
    execute_and_format(client, options, "screenshot", &payload, None)
}

pub(super) fn eval_command(
    args: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    use std::io::Read;
    let expression = match args {
        [flag] if flag == "--stdin" => {
            let mut buffer = String::new();
            std::io::stdin()
                .read_to_string(&mut buffer)
                .map_err(|e| bad_request(e.to_string()))?;
            buffer
        }
        [flag, encoded] if flag == "-b" => {
            let decoded =
                base64::Engine::decode(&base64::engine::general_purpose::STANDARD, encoded)
                    .map_err(|e| bad_request(format!("-b base64 decode failed: {e}")))?;
            String::from_utf8_lossy(&decoded).into_owned()
        }
        [expression] => expression.clone(),
        _ => {
            return Err(bad_request(
                "eval requires exactly one expression, --stdin, or -b <base64>",
            ))
        }
    };
    execute_and_format(
        client,
        options,
        "eval",
        &json!({"expression": expression}),
        Some("get"),
    )
}

pub(super) fn get_command(
    args: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    let Some(kind) = args.first() else {
        return Ok(get_usage());
    };
    let mut payload = json!({"kind": kind});
    match kind.as_str() {
        "attr" => {
            if args.len() != 3 {
                return Err(bad_request("get attr requires exactly <selector> <attr>"));
            }
            payload["selector"] = json!(args[1]);
            payload["attr"] = json!(args[2]);
        }
        "title" | "url" | "viewport" | "scroll" | "content" => {
            if args.len() != 1 {
                return Err(bad_request(format!("get {kind} takes no selector")));
            }
        }
        "text" | "html" | "value" | "count" | "box" | "styles" => {
            if args.len() != 2 {
                return Err(bad_request(format!(
                    "get {kind} requires exactly one selector"
                )));
            }
            payload["selector"] = json!(args[1]);
        }
        other => {
            return Err(bad_request(format!(
                "Unknown get kind: {other}\n{}",
                get_usage().trim_end()
            )))
        }
    }
    execute_and_format(client, options, "get", &payload, Some("get"))
}

pub(super) fn read_command(
    args: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    let mut raw = false;
    let mut json_output = options.json_output;
    let mut timeout = 25_000i64;
    let mut url = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--raw" => raw = true,
            "--json" => json_output = true,
            "--timeout" => {
                index += 1;
                timeout = args
                    .get(index)
                    .ok_or_else(|| bad_request("--timeout requires a value"))?
                    .parse::<i64>()
                    .map_err(|_| bad_request("--timeout must be an integer"))?;
                if timeout <= 0 {
                    return Err(bad_request("--timeout must be positive"));
                }
            }
            value if url.is_none() => url = Some(value.to_string()),
            value => return Err(bad_request(format!("Unknown read argument {value:?}"))),
        }
        index += 1;
    }
    if let Some(url) = url {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| bad_request(e.to_string()))?;
        let result = runtime
            .block_on(fetch_agent_text(&url, raw, timeout as u64))
            .map_err(bad_request)?;
        return Ok(if json_output {
            json_dumps(&result) + "\n"
        } else {
            format_result("read", &result)
        });
    }
    let result = client
        .execute(&options.session, "read", &json!({}))
        .map_err(to_daemon_error)?;
    Ok(if json_output {
        json_dumps(&result) + "\n"
    } else {
        format_result("read", &result)
    })
}

pub(super) fn tab_command(
    args: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    let Some(action) = args.first() else {
        return execute_and_format(client, options, "tab-list", &json!({}), Some("get"));
    };
    match action.as_str() {
        "list" => {
            require_no_args(&args[1..], "tab list")?;
            execute_and_format(client, options, "tab-list", &json!({}), Some("get"))
        }
        "new" => {
            let mut payload = json!({});
            let mut index = 1;
            while index < args.len() {
                match args[index].as_str() {
                    "--label" => {
                        index += 1;
                        payload["label"] = json!(args
                            .get(index)
                            .ok_or_else(|| bad_request("--label requires a value"))?);
                    }
                    value if payload.get("url").is_none() => payload["url"] = json!(value),
                    value => {
                        return Err(bad_request(format!("Unknown tab new argument {value:?}")))
                    }
                }
                index += 1;
            }
            execute_and_format(client, options, "tab-new", &payload, None)
        }
        "switch" => {
            if args.len() != 2 {
                return Err(bad_request("tab switch requires exactly one target"));
            }
            execute_and_format(
                client,
                options,
                "tab-switch",
                &json!({"target": args[1]}),
                None,
            )
        }
        "close" => {
            if args.len() > 2 {
                return Err(bad_request("tab close accepts at most one target"));
            }
            let payload = args
                .get(1)
                .map_or_else(|| json!({}), |target| json!({"target":target}));
            execute_and_format(client, options, "tab-close", &payload, None)
        }
        other => Err(bad_request(format!(
            "Unknown tab action {other:?}; use list, new, switch, or close"
        ))),
    }
}

pub(super) fn dialog_command(
    args: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    let action = args.first().map(String::as_str).unwrap_or("status");
    let mut payload = json!({"action": action});
    match action {
        "status" | "dismiss" if args.len() == 1 || args.is_empty() => {}
        "accept" if args.len() <= 2 => {
            if let Some(text) = args.get(1) {
                payload["text"] = json!(text);
            }
        }
        "status" | "dismiss" | "accept" => {
            return Err(bad_request(format!(
                "dialog {action} received too many arguments"
            )))
        }
        _ => return Err(bad_request("dialog supports status, accept, or dismiss")),
    }
    execute_and_format(client, options, "dialog", &payload, None)
}

fn validate_cookie_options(
    args: &[String],
    value_options: &[&str],
    boolean_options: &[&str],
) -> Result<(), DaemonError> {
    let mut index = 0;
    while index < args.len() {
        let option = args[index].as_str();
        if boolean_options.contains(&option) {
            index += 1;
        } else if value_options.contains(&option) {
            if args.get(index + 1).is_none() {
                return Err(bad_request(format!("{option} requires a value")));
            }
            index += 2;
        } else {
            return Err(bad_request(format!("unknown cookies option {option:?}")));
        }
    }
    Ok(())
}

pub(super) fn cookies_command(
    args: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    let Some(action) = args.first() else {
        return execute_and_format(
            client,
            options,
            "cookies",
            &json!({"action":"list","include_sensitive":false}),
            Some("get"),
        );
    };
    let mut payload = json!({"action": action});
    match action.as_str() {
        "set" => {
            if args.len() < 3 {
                return Err(bad_request("cookies set requires <name> <value>"));
            }
            validate_cookie_options(
                &args[3..],
                &[
                    "--domain",
                    "--path",
                    "--context",
                    "--source-origin",
                    "--user-context",
                ],
                &[],
            )?;
            payload["name"] = json!(args[1]);
            payload["value"] = json!(args[2]);
            if let Some(domain) = flag_value(&args[3..], "--domain")? {
                payload["domain"] = json!(domain);
            }
            if let Some(path) = flag_value(&args[3..], "--path")? {
                payload["path"] = json!(path);
            }
        }
        "list" => {
            validate_cookie_options(
                &args[1..],
                &[
                    "--domain",
                    "--name",
                    "--path",
                    "--max-cookies",
                    "--context",
                    "--source-origin",
                    "--user-context",
                ],
                &["--include-sensitive"],
            )?;
            if args.iter().any(|value| value == "--include-sensitive") {
                payload["include_sensitive"] = json!(true);
            }
            for (flag, key) in [
                ("--domain", "domain"),
                ("--name", "name"),
                ("--path", "path"),
            ] {
                if let Some(value) = flag_value(&args[1..], flag)? {
                    payload[key] = json!(value);
                }
            }
            if let Some(value) = flag_value(&args[1..], "--max-cookies")? {
                payload["max_cookies"] = json!(value
                    .parse::<u64>()
                    .map_err(|_| bad_request("--max-cookies must be an integer"))?);
            }
        }
        "export" => {
            payload["path"] = json!(args
                .get(1)
                .ok_or_else(|| bad_request("cookies export requires <path>"))?);
            validate_cookie_options(
                &args[2..],
                &[
                    "--domain",
                    "--cookie-path",
                    "--format",
                    "--max-cookies",
                    "--context",
                    "--source-origin",
                    "--user-context",
                ],
                &["--include-sensitive"],
            )?;
            if args.iter().any(|value| value == "--include-sensitive") {
                payload["include_sensitive"] = json!(true);
            }
            if let Some(value) = flag_value(&args[2..], "--domain")? {
                payload["domain"] = json!(value);
            }
            if let Some(value) = flag_value(&args[2..], "--cookie-path")? {
                payload["cookie_path"] = json!(value);
            }
            if let Some(value) = flag_value(&args[2..], "--format")? {
                payload["format"] = json!(value);
            }
            if let Some(value) = flag_value(&args[2..], "--max-cookies")? {
                payload["max_cookies"] = json!(value
                    .parse::<u64>()
                    .map_err(|_| bad_request("--max-cookies must be an integer"))?);
            }
        }
        "import" => {
            let value = args
                .get(1)
                .ok_or_else(|| bad_request("cookies import requires <json-array>"))?;
            validate_cookie_options(
                &args[2..],
                &["--context", "--source-origin", "--user-context"],
                &[],
            )?;
            payload["cookies"] = serde_json::from_str(value)
                .map_err(|_| bad_request("cookie import must be a JSON array"))?;
        }
        "clear" => validate_cookie_options(
            &args[1..],
            &["--context", "--source-origin", "--user-context"],
            &[],
        )?,
        other => {
            return Err(bad_request(format!(
                "cookies supports list, set, clear, import, or export (got {other})"
            )))
        }
    }
    for (flag, key) in [
        ("--context", "context"),
        ("--source-origin", "source_origin"),
        ("--user-context", "user_context"),
    ] {
        if let Some(value) = flag_value(args, flag)? {
            payload[key] = json!(value);
        }
    }
    execute_and_format(client, options, "cookies", &payload, Some("get"))
}

pub(super) fn storage_command(
    args: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    let Some(area) = args.first() else {
        return Err(bad_request("storage requires local|session"));
    };
    if !matches!(
        area.as_str(),
        "local" | "session" | "all" | "indexeddb" | "cache" | "opfs" | "workers"
    ) {
        return Err(bad_request(
            "storage requires local|session|all|indexeddb|cache|opfs|workers",
        ));
    }
    let mut payload = json!({"area": area});
    let rest = &args[1..];
    if !matches!(area.as_str(), "local" | "session") {
        let action = rest.first().map(String::as_str).unwrap_or("list");
        payload["action"] = json!(action);
        let positional = &rest[usize::from(!rest.is_empty())..];
        match (area.as_str(), action) {
            (_, "list" | "inspect") => {}
            ("indexeddb", "delete-db") => {
                payload["database"] = json!(positional
                    .first()
                    .ok_or_else(|| bad_request("delete-db requires <database>"))?)
            }
            ("indexeddb", "clear") => {
                if positional.len() < 2 {
                    return Err(bad_request("indexeddb clear requires <database> <store>"));
                }
                payload["database"] = json!(positional[0]);
                payload["store"] = json!(positional[1]);
            }
            ("indexeddb", "delete") => {
                if positional.len() < 3 {
                    return Err(bad_request(
                        "indexeddb delete requires <database> <store> <json-key>",
                    ));
                }
                payload["database"] = json!(positional[0]);
                payload["store"] = json!(positional[1]);
                payload["key"] = serde_json::from_str(&positional[2])
                    .map_err(|_| bad_request("key must be JSON"))?;
            }
            ("indexeddb", "put") => {
                if positional.len() < 3 {
                    return Err(bad_request(
                        "indexeddb put requires <database> <store> <json-record> [json-key]",
                    ));
                }
                payload["database"] = json!(positional[0]);
                payload["store"] = json!(positional[1]);
                payload["record"] = serde_json::from_str(&positional[2])
                    .map_err(|_| bad_request("record must be JSON"))?;
                if let Some(key) = positional.get(3) {
                    payload["key"] =
                        serde_json::from_str(key).map_err(|_| bad_request("key must be JSON"))?;
                }
            }
            ("cache", "delete-cache" | "clear") => {
                payload["name"] = json!(positional
                    .first()
                    .ok_or_else(|| bad_request("delete-cache requires <name>"))?)
            }
            ("cache", "delete-entry") => {
                if positional.len() < 2 {
                    return Err(bad_request("delete-entry requires <name> <url>"));
                }
                payload["name"] = json!(positional[0]);
                payload["url"] = json!(positional[1]);
            }
            ("cache", "put") => {
                if positional.len() < 3 {
                    return Err(bad_request("cache put requires <name> <url> <body>"));
                }
                payload["name"] = json!(positional[0]);
                payload["url"] = json!(positional[1]);
                payload["body"] = json!(positional[2]);
            }
            ("opfs", "read" | "delete" | "mkdir") => {
                payload["path"] = json!(positional
                    .first()
                    .ok_or_else(|| bad_request("OPFS action requires <path>"))?)
            }
            ("opfs", "move") => {
                if positional.len() < 2 {
                    return Err(bad_request("opfs move requires <from> <to>"));
                }
                payload["from"] = json!(positional[0]);
                payload["to"] = json!(positional[1]);
            }
            ("all", "persist") => {}
            ("opfs", "write") => {
                if positional.len() < 2 {
                    return Err(bad_request("opfs write requires <path> <content>"));
                }
                payload["path"] = json!(positional[0]);
                payload["content"] = json!(positional[1]);
            }
            ("workers", "unregister" | "update") => {
                payload["scope"] = json!(positional
                    .first()
                    .ok_or_else(|| bad_request("worker action requires <scope>"))?)
            }
            _ => {
                return Err(bad_request(format!(
                    "Unsupported storage action {area} {action}"
                )))
            }
        }
        for (flag, key) in [
            ("--include-sensitive", "include_sensitive"),
            ("--include-bodies", "include_bodies"),
            ("--all-frames", "all_frames"),
        ] {
            if rest.iter().any(|value| value == flag) {
                payload[key] = json!(true);
            }
        }
        if let Some(context) = flag_value(rest, "--context")? {
            payload["context"] = json!(context);
        }
        for (flag, key) in [
            ("--max-databases", "max_databases"),
            ("--max-stores", "max_stores"),
            ("--max-records", "max_records"),
            ("--max-caches", "max_caches"),
            ("--max-entries", "max_entries"),
            ("--max-files", "max_files"),
            ("--max-file-depth", "max_file_depth"),
            ("--max-workers", "max_workers"),
            ("--max-bytes", "max_bytes"),
            ("--max-item-bytes", "max_item_bytes"),
        ] {
            if let Some(value) = flag_value(rest, flag)? {
                payload[key] = json!(value
                    .parse::<u64>()
                    .map_err(|_| bad_request(format!("{flag} must be an integer")))?);
            }
        }
        return execute_and_format(client, options, "storage", &payload, Some("get"));
    }
    if rest.is_empty() || rest[0] == "list" {
        payload["action"] = json!("list");
    } else if rest[0] == "set" {
        if rest.len() < 3 {
            return Err(bad_request("storage set requires <key> <value>"));
        }
        payload["action"] = json!("set");
        payload["key"] = json!(rest[1]);
        payload["value"] = json!(rest[2]);
    } else if rest[0] == "clear" {
        payload["action"] = json!("clear");
    } else if rest[0] == "get" {
        payload["action"] = json!("get");
        payload["key"] = json!(rest
            .get(1)
            .ok_or_else(|| bad_request("storage get requires <key>"))?);
    } else {
        payload["action"] = json!("get");
        payload["key"] = json!(rest[0]);
    }
    if rest.iter().any(|value| value == "--include-sensitive") {
        payload["include_sensitive"] = json!(true);
    }
    if rest.iter().any(|value| value == "--all-frames") {
        payload["all_frames"] = json!(true);
    }
    if let Some(context) = flag_value(rest, "--context")? {
        payload["context"] = json!(context);
    }
    execute_and_format(client, options, "storage", &payload, Some("get"))
}
