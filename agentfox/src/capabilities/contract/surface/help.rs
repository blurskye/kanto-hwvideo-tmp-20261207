use super::*;

pub(crate) fn family_actions(name: &str) -> Option<Vec<&'static str>> {
    match name {
        "command" => Some(native_daemon_commands()),
        "inspect" => Some(vec!["graph"]),
        "debuggee-status" => Some(vec!["measure"]),
        "tab" => Some(vec!["list", "new", "switch", "close"]),
        "events" => Some(vec!["read", "wait", "follow"]),
        "completion" => Some(vec!["bash"]),
        "session" => Some(vec!["open", "list", "info", "close", "net-check", "id"]),
        other => native_command_spec(other)
            .and_then(|spec| {
                spec.fields.iter().find(|f| {
                    f.name
                        == if matches!(other, "get" | "set") {
                            "kind"
                        } else {
                            "action"
                        }
                })
            })
            .map(|field| {
                scalar_parts(&field.schema)
                    .expect("family discriminator is scalar")
                    .1
                    .to_vec()
            }),
    }
}
pub(crate) fn valid_help_action(name: &str, action: &str) -> bool {
    family_actions(name).is_some_and(|actions| actions.contains(&action))
}

fn command_help(name: &str) -> Option<&'static CommandHelp> {
    COMMAND_HELP.iter().find(|item| item.name == name)
}
fn action_help(family: &str, action: &str) -> Option<&'static ActionHelp> {
    if !family_actions(family).is_some_and(|actions| actions.contains(&action)) {
        return None;
    }
    ACTION_HELP
        .iter()
        .find(|item| item.family == family && item.action == action)
}
fn action_help_records() -> Vec<Value> {
    let mut records = Vec::new();
    for family in [
        "session",
        "identity",
        "network",
        "console",
        "errors",
        "runtime",
        "debug",
        "debuggee-status",
        "dom",
        "storage",
        "cookies",
        "download",
        "clipboard",
        "permissions",
        "browsing-data",
        "tab",
        "dialog",
        "set",
        "get",
        "command",
        "inspect",
    ] {
        let Some(actions) = family_actions(family) else {
            continue;
        };
        for action in actions {
            if let Some(item) = action_help(family, action) {
                records.push(action_json(item));
            } else if family == "command" {
                let spec = native_command_spec(action).expect("command");
                records.push(json!({"family":"command","action":action,"summary":format!("Invoke canonical native command {action}."),"usage":format!("agentfox command {action} JSON_OBJECT"),"argumentSchema":manifest_object_schema(spec),"defaults":spec.defaults,"bounds":spec.bounds,"classification":spec.classification,"example":format!("agentfox command {action} '{}'",spec.example),"supported":true}));
            } else {
                let command = match family {
                    "tab" => match action {
                        "list" => "tab-list",
                        "new" => "tab-new",
                        "switch" => "tab-switch",
                        _ => "tab-close",
                    },
                    "inspect" => "inspect",
                    "debuggee-status" => "debuggee-status",
                    other => other,
                };
                let spec = native_command_spec(command).expect("family command");
                records.push(json!({"family":family,"action":action,"summary":format!("{action} operation for {family}."),"usage":format!("agentfox {family} {action}"),"argumentSchema":{"type":"cli-argv","parserAdmissionTested":false},"defaults":spec.defaults,"bounds":spec.bounds,"classification":spec.classification,"supported":true}));
            }
        }
    }
    records
}
fn field_names(spec: &NativeCommandSpec, required: bool) -> String {
    let names = spec
        .fields
        .iter()
        .filter(|field| (field.required_when == RequiredWhen::Always) == required)
        .map(|field| field.name)
        .collect::<Vec<_>>();
    if names.is_empty() {
        "none".into()
    } else {
        names.join(",")
    }
}
fn cli_argument_schema(usage: &str) -> Value {
    json!({"type":"cli-argv","syntax":usage,"parserContract":"examples are parser-admission tested"})
}
fn command_json(item: &CommandHelp) -> Value {
    json!({"name":item.name,"action":item.action,"summary":item.summary,"usage":item.usage,"arguments":item.arguments,"argumentSchema":cli_argument_schema(item.usage),"defaults":item.defaults,"bounds":item.bounds,"classification":item.classification,"example":item.example,"supported":true})
}
fn action_json(item: &ActionHelp) -> Value {
    let linked = if item.family == "command" {
        object_schema(native_command_spec(item.action).expect("native command"))
    } else {
        json!({"type":"cli-argv","syntax":item.usage,"parserAdmissionTested":true})
    };
    json!({"family":item.family,"action":item.action,"summary":item.summary,"usage":item.usage,"arguments":item.arguments,"argumentSchema":linked,"defaults":item.defaults,"bounds":item.bounds,"classification":item.classification,"example":item.example,"supported":true})
}

pub(crate) fn bash_completion() -> String {
    let mut families = String::new();
    for name in KNOWN_COMMANDS {
        if let Some(actions) = family_actions(name).filter(|actions| !actions.is_empty()) {
            families.push_str(&format!("      {name}) words='{}' ;;\n", actions.join(" ")));
        }
    }
    let commands = KNOWN_COMMANDS.join(" ");
    format!(
        r#"_agentfox() {{
  local cur="${{COMP_WORDS[COMP_CWORD]}}" words='{commands}' command='' i
  for ((i = 1; i < COMP_CWORD; i++)); do
    case "${{COMP_WORDS[i]}}" in
      --session|--account|--profile|--restore|--engine-transport|--bidi-port|--host|--port|--token|--state-dir|--timeout) ((i++)) ;;
      -*) ;;
      *) command="${{COMP_WORDS[i]}}"; break ;;
    esac
  done
  if [[ -n $command ]]; then
    words=''
    case "$command" in
{families}    esac
  fi
  COMPREPLY=($(compgen -W "$words" -- "$cur"))
}}
complete -F _agentfox agentfox
"#
    )
}

pub fn help(path: &[String]) -> String {
    let Some(name) = path.first().map(String::as_str) else {
        return r#"AgentFox — managed browser automation for agents
Usage: agentfox [options] <command> [arguments]

Quick start:
  agentfox open https://example.com
  agentfox snapshot -i
  agentfox click @e1

Keep a login:
  agentfox --account work open https://example.com

Run browsers in parallel:
  agentfox --session task-a open https://example.com

Everyday commands:
  open snapshot click fill type press get read find wait screenshot tab close events version

Common options:
  --account NAME   persistent login and browser state
  --session NAME   live browser name for parallel tasks
  --json           machine-readable output
  --headed         show AgentFox on the desktop
  --web-push       enable Web Push for this new browser session

Learn more:
  agentfox help COMMAND
  agentfox help FAMILY ACTION
  agentfox help commands
  agentfox help options
  agentfox skill
"#
        .to_string();
    };
    if name == "net" {
        return "Usage: agentfox net check\n\nAlias for session net-check. Probes exit IP, hostname reachability and WebRTC ICE from the selected browser.\n".into();
    }
    if name == "events" {
        return "Usage: agentfox events read|wait [--after ID] [--stream-id ID] [--limit N] [--kind KIND]... [--origin ORIGIN]...\n       agentfox events wait [--wait-ms MS] (plus read flags)\n       agentfox events follow [--session NAME] [--format ndjson] [--after ID] [--kind KIND]... [--origin ORIGIN]...\n\nRead, wait, and follow start at the live tail (only new events) unless you pass a cursor. Use --after 0 to replay. Nonzero resume cursors require --stream-id: pass nextCursor as --after and streamId as --stream-id. Follow emits NDJSON.\n".into();
    }
    if name == "tab-resource" {
        return "Usage: agentfox tab-resource status [--target TAB | --resource HANDLE]\n       agentfox tab-resource get-policy|clear-policy|freeze|thaw|discard [--target TAB]\n       agentfox tab-resource set-policy [--target TAB] --frozen true|false\n       agentfox tab-resource list-discarded\n       agentfox tab-resource restore --resource HANDLE\n\nTAB is a top-level ID, label, or zero-based index; default is the active tab. Select another tab before discard. List-discarded recovers handles. Restore selects the tab; take a new snapshot even when the context ID is unchanged.\n".into();
    }
    if name == "completion" {
        return "Usage: agentfox [--json] completion bash\n\nInstall for this Bash session: source <(agentfox completion bash)\nJSON output contains the script in the script field.\n".into();
    }
    if name == "commands" {
        return format!(
            "All AgentFox commands:\n  {}\n\nUse `agentfox help COMMAND` for details.\n",
            KNOWN_COMMANDS.join(" ")
        );
    }
    if name == "options" {
        let options = GLOBAL_OPTIONS
            .iter()
            .map(|(flag, default, meaning)| format!("  {flag:<28} default: {default}; {meaning}"))
            .collect::<Vec<_>>()
            .join("\n");
        return format!("All AgentFox options:\n{options}\n");
    }
    if let Some(actions) = family_actions(name) {
        if let Some(action) = path.get(1).map(String::as_str) {
            if !actions.contains(&action) {
                return format!(
                    "Unknown action {action:?} for {name}. Valid actions: {}",
                    actions.join(" ")
                );
            };
            if name == "command" {
                let spec = native_command_spec(action).unwrap();
                return format!("Usage: agentfox command {} JSON_OBJECT\n\nPayload schema:\n  required: {}; optional: {}\n\nDefaults:\n  {}\n\nBounds:\n  {}\n\nClassification:\n  {}\n\nExample:\n  agentfox command {} '{}'\n",spec.name,field_names(spec,true),field_names(spec,false),spec.defaults,spec.bounds,spec.classification,spec.name,spec.example);
            };
            if let Some(item) = action_help(name, action) {
                return format!("Usage: {}\n\nSummary:\n  {}\n\nFlags/arguments:\n  {}\n\nDefaults:\n  {}\n\nBounds:\n  {}\n\nClassification:\n  {}\n\nExample:\n  {}\n",item.usage,item.summary,item.arguments,item.defaults,item.bounds,item.classification,item.example);
            }
            let command = if name == "tab" {
                match action {
                    "list" => "tab-list",
                    "new" => "tab-new",
                    "switch" => "tab-switch",
                    _ => "tab-close",
                }
            } else {
                name
            };
            let spec = native_command_spec(command).expect("canonical action family");
            return format!("Usage: agentfox {name} {action}\n\nSummary:\n  {action} operation for {name}.\n\nDefaults:\n  {}\n\nBounds:\n  {}\n\nClassification:\n  {}\n", spec.defaults, spec.bounds, spec.classification);
        }
        return format!(
            "Usage: agentfox {name} ACTION\n\nActions:\n  {}\n",
            actions.join(" ")
        );
    }
    if let Some(item) = command_help(name) {
        return format!("Usage: {}\n\nSummary:\n  {}\n\nFlags/arguments:\n  {}\n\nDefaults:\n  {}\n\nBounds:\n  {}\n\nClassification:\n  {}\n\nExample:\n  {}\n",item.usage,item.summary,item.arguments,item.defaults,item.bounds,item.classification,item.example);
    }
    format!("Unknown command {name:?}.\n\n{}", help(&[]))
}

#[cfg(test)]
fn shell_words(input: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for character in input.chars() {
        if escaped {
            current.push(character);
            escaped = false;
            continue;
        }
        if character == char::from(92) && quote != Some(char::from(39)) {
            escaped = true;
            continue;
        }
        if let Some(delimiter) = quote {
            if character == delimiter {
                quote = None;
            } else {
                current.push(character);
            }
            continue;
        }
        if character == char::from(39) || character == char::from(34) {
            quote = Some(character);
        } else if character.is_whitespace() {
            if !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
        } else {
            current.push(character);
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}
#[cfg(test)]
pub fn registered_examples() -> Vec<(String, Vec<String>)> {
    COMMAND_HELP
        .iter()
        .map(|item| {
            (
                item.name.to_string(),
                shell_words(item.example.strip_prefix("agentfox ").expect("prefix")),
            )
        })
        .chain(ACTION_HELP.iter().map(|item| {
            let example = item
                .example
                .strip_prefix("AGENTFOX_DEBUG_ACCESS=1 ")
                .unwrap_or(item.example)
                .strip_prefix("agentfox ")
                .expect("prefix");
            (
                format!("{} {}", item.family, item.action),
                shell_words(example),
            )
        }))
        .collect()
}

pub fn manifest() -> Value {
    let families = [
        "network",
        "console",
        "errors",
        "runtime",
        "debug",
        "debuggee-status",
        "dom",
        "storage",
        "cookies",
        "download",
        "clipboard",
        "permissions",
        "browsing-data",
        "tab",
        "dialog",
        "events",
        "tab-resource",
        "set",
        "get",
        "command",
        "inspect",
    ]
    .iter()
    .filter_map(|name| {
        family_actions(name).map(|actions| json!({"name": name, "actions": actions}))
    })
    .collect::<Vec<_>>();
    json!({
        "nativeSurfaceAvailable": true,
        "toolCount": 6,
        "commands": KNOWN_COMMANDS,
        "commandHelp": COMMAND_HELP.iter().map(command_json).collect::<Vec<_>>(),
        "cliAliases": {"net check":"session net-check"},
        "nativeDaemonCommands": native_daemon_commands(),
        "nativeCommandHelp": NATIVE_COMMAND_SPECS.iter().map(native_command_json).collect::<Vec<_>>(),
        "families": families,
        "actionHelp": action_help_records(),
        "globalOptions": GLOBAL_OPTIONS.iter().map(|(flag, default, meaning)| json!({"flag": flag, "default": default, "meaning": meaning})).collect::<Vec<_>>(),
        "surfaces": ["cli", "http", "mcp"],
        "httpCommandRoutes": HTTP_COMMAND_ROUTES,
        "mcpTools": MCP_TOOL_NAMES,
        "mcpToolSchemas": mcp_tools(),
        "mcpToolCount": 6,
        "surfaceGeneration": "native-contract-v3",
        "nativeCommandCount": NATIVE_COMMAND_SPECS.len(),
        "parity": {"cli": "command", "http": "POST /command", "mcp": "browser.command"},
    })
}
