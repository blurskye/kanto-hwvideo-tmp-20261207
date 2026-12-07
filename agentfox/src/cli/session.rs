use super::*;

pub(super) fn set_command(
    args: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    let Some(kind) = args.first() else {
        return Ok(if options.json_output {
            json_dumps(&json!({"success": true, "text": set_usage()})) + "\n"
        } else {
            set_usage()
        });
    };
    let mut payload = json!({"kind": kind});
    match kind.as_str() {
        "viewport" => {
            if !(3..=4).contains(&args.len()) {
                return Err(bad_request("set viewport requires <w> <h> [scale]"));
            }
            payload["width"] = json!(args[1]
                .parse::<i64>()
                .map_err(|_| bad_request("width must be an integer"))?);
            payload["height"] = json!(args[2]
                .parse::<i64>()
                .map_err(|_| bad_request("height must be an integer"))?);
            if let Some(scale) = args.get(3) {
                let scale = scale
                    .parse::<f64>()
                    .map_err(|_| bad_request("scale must be a number"))?;
                if !scale.is_finite() || scale <= 0.0 || scale > 10.0 {
                    return Err(bad_request("scale must be between 0 and 10"));
                }
                payload["scale"] = json!(scale);
            }
        }
        "geo" => {
            if args.len() != 3 {
                return Err(bad_request("set geo requires <lat> <lng>"));
            }
            payload["lat"] = json!(args[1]
                .parse::<f64>()
                .map_err(|_| bad_request("lat must be a number"))?);
            payload["lng"] = json!(args[2]
                .parse::<f64>()
                .map_err(|_| bad_request("lng must be a number"))?);
        }
        "offline" => {
            if args.len() > 2 {
                return Err(bad_request("set offline accepts at most on|off"));
            }
            let enabled = if args.len() == 1 {
                true
            } else {
                !matches!(args[1].to_lowercase().as_str(), "off" | "false" | "0")
            };
            payload["enabled"] = json!(enabled);
        }
        "headers" => {
            if args.len() != 2 {
                return Err(bad_request("set headers requires <json>"));
            }
            let headers: Value = serde_json::from_str(&args[1])
                .map_err(|_| bad_request("set headers expects a JSON object"))?;
            if !headers.is_object() {
                return Err(bad_request("set headers expects a JSON object"));
            }
            payload["headers"] = headers;
        }
        "credentials" => {
            if args.len() != 3 {
                return Err(bad_request(
                    "set credentials requires <username> <password>",
                ));
            }
            payload["username"] = json!(args[1]);
            payload["password"] = json!(args[2]);
        }
        "media" => {
            if args.len() != 2 {
                return Err(bad_request("set media requires dark|light|no-preference"));
            }
            payload["scheme"] = json!(args[1]);
        }
        "device" => {
            if args.len() != 2 {
                return Err(bad_request("set device requires <name>"));
            }
            payload["name"] = json!(args[1]);
        }
        other => return Err(bad_request(format!("Unknown set kind {other}"))),
    }
    validate_generic_command_payload("set", &payload, native_backend_selected())?;
    execute_and_format(client, options, "set", &payload, None)
}

pub(super) fn identity_command(
    args: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    let args = if args.first().is_some_and(|value| value == "list") {
        &args[1..]
    } else {
        args
    };
    let filter = match args {
        [] => "all",
        [value] if value == "--all" => "all",
        [value] if value == "--active" => "active",
        [value] if value == "--inactive" => "inactive",
        _ => {
            return Err(bad_request(
                "identity accepts list and one of --all, --active, or --inactive",
            ))
        }
    };
    let result = client
        .execute(
            &options.session,
            "identity",
            &json!({"action":"list","filter":filter}),
        )
        .map_err(to_daemon_error)?;
    if options.json_output {
        return Ok(json_dumps(&result) + "\n");
    }
    let mut lines = Vec::new();
    for entry in result["identities"].as_array().into_iter().flatten() {
        let sessions = entry["sessions"]
            .as_array()
            .map(|values| {
                values
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .unwrap_or_default();
        lines.push(format!(
            "{:<8} {:<8} {:<20} {:<20} {}",
            entry["status"].as_str().unwrap_or("inactive"),
            entry["kind"].as_str().unwrap_or("profile"),
            entry["name"].as_str().unwrap_or(""),
            sessions,
            entry["profile"].as_str().unwrap_or("")
        ));
    }
    let warning = if result["truncated"] == true {
        "Inventory truncated: more retained identities exist.\n"
    } else {
        ""
    };
    if lines.is_empty() {
        Ok(format!("No browser identities found.\n{warning}"))
    } else {
        Ok(format!(
            "{:<8} {:<8} {:<20} {:<20} {}\n{}\n{warning}",
            "STATUS",
            "KIND",
            "NAME",
            "SESSIONS",
            "PROFILE",
            lines.join("\n")
        ))
    }
}

pub(super) fn session_command(
    args: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    let Some(action) = args.first() else {
        let payload = json!({"success": true, "session": options.session});
        return Ok(if options.json_output {
            json_dumps(&payload) + "\n"
        } else {
            format_result("session", &payload)
        });
    };
    match action.as_str() {
        "open" | "list" | "info" | "close" | "net-check" => {
            require_no_args(&args[1..], &format!("session {action}"))?;
            let mut payload = json!({"action":action});
            if action == "open" {
                payload = with_session_options(options, payload);
            }
            let result = client
                .execute(&options.session, "session", &payload)
                .map_err(to_daemon_error)?;
            Ok(if options.json_output {
                json_dumps(&result) + "\n"
            } else if action == "list" {
                format_result("sessions", &result)
            } else if action == "close" {
                format_result("close", &result)
            } else {
                serde_json::to_string_pretty(&result).unwrap_or_default() + "\n"
            })
        }
        "id" => {
            let mut prefix = "agentfox".to_string();
            let mut scope = "cwd".to_string();
            let mut index = 1;
            while index < args.len() {
                let flag = args[index].as_str();
                if !matches!(flag, "--prefix" | "--scope") {
                    return Err(bad_request(format!("Unknown session id option {flag:?}")));
                }
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| bad_request(format!("{flag} requires a value")))?;
                if flag == "--prefix" {
                    prefix = value.clone();
                } else {
                    scope = value.clone();
                }
                index += 1;
            }
            let source = if scope == "cwd" || scope == "worktree" {
                std::env::current_dir()
                    .map(|d| d.to_string_lossy().into_owned())
                    .unwrap_or_default()
            } else {
                scope
            };
            let digest = sha1_hex(&source);
            let session = format!("{prefix}-{digest}");
            Ok(if options.json_output {
                json_dumps(&json!({"success": true, "session": session})) + "\n"
            } else {
                format!("{session}\n")
            })
        }
        other => Err(bad_request(format!(
            "session supports open, list, info, close, or id (got {other})"
        ))),
    }
}

pub(super) fn sha1_hex(input: &str) -> String {
    use sha1::{Digest, Sha1};
    let mut hasher = Sha1::new();
    hasher.update(input.as_bytes());
    let digest = hasher.finalize();
    digest
        .iter()
        .take(5)
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
}

pub(super) fn close_command(
    args: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    let result = match args {
        [] => client
            .close_session(&options.session)
            .map_err(to_daemon_error)?,
        [flag] if flag == "--all" => client.close_all().map_err(to_daemon_error)?,
        _ => return Err(bad_request("close accepts only --all")),
    };
    Ok(if options.json_output {
        json_dumps(&result) + "\n"
    } else {
        format_result("close", &result)
    })
}

pub(super) fn batch_command(
    args: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    let json_mode = args.iter().any(|a| a == "--json");
    let bail = args.iter().any(|a| a == "--bail");
    let commands: Vec<String> = args
        .iter()
        .filter(|a| a.as_str() != "--json" && a.as_str() != "--bail")
        .cloned()
        .collect();
    let parsed: Vec<Vec<String>> = if json_mode && commands.is_empty() {
        use std::io::Read;
        let mut buffer = String::new();
        std::io::stdin()
            .read_to_string(&mut buffer)
            .map_err(|e| bad_request(e.to_string()))?;
        let loaded: Value = serde_json::from_str(&buffer)
            .map_err(|_| bad_request("batch JSON input must be an array"))?;
        let Some(list) = loaded.as_array() else {
            return Err(bad_request("batch JSON input must be an array"));
        };
        list.iter()
            .map(|item| match item {
                Value::Array(items) => items
                    .iter()
                    .filter_map(|v| v.as_str())
                    .map(|s| s.to_string())
                    .collect(),
                Value::String(s) => batch_words(s),
                _ => vec![],
            })
            .collect()
    } else {
        commands.iter().map(|c| batch_words(c)).collect()
    };
    let mut results: Vec<Value> = Vec::new();
    let mut text_parts: Vec<String> = Vec::new();
    let nested_options = with_json(options, json_mode || options.json_output);
    for command_argv in parsed {
        match run_command(&command_argv, &nested_options, client) {
            Ok(text) => {
                text_parts.push(text.clone());
                let output = serde_json::from_str(text.trim()).unwrap_or_else(|_| json!(text));
                results.push(json!({"success": true, "output": output}));
            }
            Err(e) => {
                results.push(json!({"success": false, "error": e.message}));
                if bail {
                    break;
                }
            }
        }
    }
    if json_mode || options.json_output {
        Ok(json_dumps(&json!(results)) + "\n")
    } else {
        Ok(text_parts.concat())
    }
}

pub(super) fn batch_words(input: &str) -> Vec<String> {
    for command in ["eval", "evaluate"] {
        if let Some(rest) = input.strip_prefix(command) {
            if rest.chars().next().is_some_and(char::is_whitespace)
                && !rest.trim_start().starts_with('-')
            {
                return vec![command.to_string(), rest.trim_start().to_string()];
            }
        }
    }
    shell_words(input)
}

pub(super) fn shell_words(input: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut chars = input.chars().peekable();
    let mut quote: Option<char> = None;
    let mut started = false;
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else {
                    current.push(c);
                }
            }
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    started = true;
                }
                ' ' | '\t' | '\n' => {
                    if started || !current.is_empty() {
                        words.push(std::mem::take(&mut current));
                        started = false;
                    }
                }
                '\\' => {
                    if let Some(next) = chars.next() {
                        current.push(next);
                        started = true;
                    }
                }
                _ => {
                    current.push(c);
                    started = true;
                }
            },
        }
    }
    if started || !current.is_empty() {
        words.push(current);
    }
    words
}

pub(super) fn debug_command(
    args: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    let action = args.first().map(String::as_str).unwrap_or("status");
    let mut payload = json!({"action": action});
    let mut index = 1;
    while index < args.len() {
        let flag = args[index].as_str();
        if flag == "--include-sensitive" {
            payload["include_sensitive"] = json!(true);
            index += 1;
            continue;
        }
        let key = match flag {
            "--context" => "context",
            "--source" => "source",
            "--query" => "query",
            "--breakpoint" => "breakpoint",
            "--heap" => "heap",
            "--path" => "path",
            "--expression" => "expression",
            "--operation" => "operation",
            "--watch" => "watch",
            "--name" => "name",
            "--value" => "value",
            "--line" => "line",
            "--column" => "column",
            "--scope" => "scope",
            "--node" => "node",
            "--offset" => "offset",
            "--limit" => "limit",
            "--max-bytes" => "maxBytes",
            other => return Err(bad_request(format!("unknown debug option {other:?}"))),
        };
        index += 1;
        let value = args
            .get(index)
            .ok_or_else(|| bad_request(format!("{flag} requires a value")))?;
        payload[key] = if matches!(
            key,
            "line" | "column" | "scope" | "node" | "offset" | "limit" | "maxBytes"
        ) {
            json!(value
                .parse::<u64>()
                .map_err(|_| bad_request(format!("{flag} must be an unsigned integer")))?)
        } else if key == "value" {
            serde_json::from_str(value).map_err(|_| bad_request("--value must be JSON"))?
        } else {
            json!(value)
        };
        index += 1;
    }
    execute_and_format(client, options, "debug", &payload, None)
}

// ---------------------------------------------------------------------------
// main command dispatch
// ---------------------------------------------------------------------------
