//! AgentFox command parsing and dispatch.
//!
//! Usage: agentfox [global options] <command> [args]
//!   agentfox daemon [--host ...] [--port ...] ...

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::{json, Map, Value};

use crate::client::{to_daemon_error, DaemonClient};
use crate::config::{parse_seconds, DaemonConfig};
use crate::errors::{bad_request, unsupported, DaemonError};
use crate::formatting::{format_result, json_dumps};
use crate::reader::fetch_agent_text;

pub const UNSUPPORTED_COMMANDS: &[(&str, &str)] = &[
    (
        "connect",
        "AgentFox uses inherited WebDriver BiDi, not Chrome CDP.",
    ),
    (
        "stream",
        "Runtime CDP streaming is unavailable in AgentFox.",
    ),
    ("mcp", "Run `agentfox mcp` as a top-level process."),
    ("state", "Use --account for persistent login state."),
    (
        "profiles",
        "Automatic Chrome profile discovery is unavailable.",
    ),
    ("dashboard", "No dashboard is bundled."),
    (
        "auth",
        "Use --account for saved logins or cookies/storage commands.",
    ),
    (
        "plugin",
        "External Chromium protocol plugins are not loaded.",
    ),
    ("confirm", "Action confirmation policy is not implemented."),
    ("deny", "Action confirmation policy is not implemented."),
    ("trace", "Chrome trace export is unavailable in AgentFox."),
    (
        "profiler",
        "Chrome DevTools profiling is unavailable in AgentFox.",
    ),
    ("record", "Video recording is not implemented."),
    ("highlight", "Overlay highlighting is not implemented."),
    (
        "window",
        "Use tabs; multiple browser windows are not implemented.",
    ),
    (
        "chat",
        "Natural-language chat is outside the browser runtime.",
    ),
    (
        "react",
        "React DevTools protocol integration is not implemented.",
    ),
    ("vitals", "Web Vitals collection is not implemented."),
    (
        "addinitscript",
        "Pass init scripts when creating a session.",
    ),
    (
        "removeinitscript",
        "Pass init scripts when creating a session.",
    ),
];

const _: () = {
    assert!(UNSUPPORTED_COMMANDS.len() == crate::capabilities::UNSUPPORTED_COMMAND_NAMES.len() + 1);
};

#[derive(Debug, Clone, Default)]
pub struct GlobalOptions {
    pub session: String,
    pub json_output: bool,
    pub debug: bool,
    pub launch_options: Value,
    pub context_options: Value,
}

pub use crate::capabilities::KNOWN_COMMANDS;

fn native_backend_selected() -> bool {
    std::env::var("AGENTFOX_BACKEND")
        .map(|backend| backend == "native-bidi-v2")
        .unwrap_or(true)
}

fn validate_generic_command_payload(
    command: &str,
    payload: &Value,
    native: bool,
) -> Result<(), DaemonError> {
    if native {
        crate::capabilities::validate_native_payload(command, payload).map_err(bad_request)?;
    }
    Ok(())
}

pub fn print_usage() {
    println!(
        "AgentFox — browser automation from one Rust binary\n\
         Usage: agentfox [global options] <command> [args]\n\n\
         Core commands: open/goto, snapshot, click, fill, type, press, read, screenshot, scroll-packed-snapshot, eval, get, find, wait, tab, close\n\
         Events: agentfox events follow --session NAME --format ndjson [--kind KIND] [--origin ORIGIN] [--after ID]\n\n\
         Browser identity:\n\
           identity list      Show active and inactive sessions, accounts, and known profiles\n\
           --account <name>  Keep login state under a clear account name\n\
           --session <name>  Select a live browser when running tasks in parallel\n\
           --profile <dir>   Use an explicit profile directory (advanced)\n\n\
         Other options: --json, --headed, --virtual, --headless, --web-push, --engine-transport <pipe|websocket>, --bidi-port <port>, --proxy <url>, --vpn <kind:/path>, --persist-network\n\
         Most users need no identity flag. To keep a login: agentfox --account work open https://example.com\n\
         Display mode is selected when each session starts; packaged builds default to native headless.\n\
         Use --headed for the real desktop, --virtual for the private GPU capsule, or --headless for headless mode.\n\
         Tip: `agentfox get` prints supported get kinds; `get viewport` and `get scroll` do not need a selector.\n"
    );
}

pub fn get_usage() -> String {
    "get usage:\n\
     agentfox get title\n\
     agentfox get url\n\
     agentfox get viewport\n\
     agentfox get scroll\n\
     agentfox get content\n\
     agentfox get text <selector>\n\
     agentfox get html <selector>\n\
     agentfox get value <selector>\n\
     agentfox get attr <selector> <name>\n\
     agentfox get count <selector>\n\
     agentfox get box <selector>\n\
     agentfox get styles <selector>\n"
        .to_string()
}

pub fn set_usage() -> String {
    "set usage:\n\
     agentfox set viewport <w> <h> [scale]\n\
     agentfox set geo <lat> <lng>\n\
     agentfox set offline [on|off]\n\
     agentfox set headers <json>\n"
        .to_string()
}

pub fn scroll_snapshot_usage() -> String {
    "website-scroll-snapshot usage:\n\
     agentfox website-scroll-snapshot [output.png|output-directory] [options]\n\
     agentfox website-scroll-snapshot --url <url> --output-dir <directory>\n\n\
     Options:\n\
       --url <url>           Open a URL and capture it in this one command\n\
       --output-dir <path>   Create compact/, frames/, and manifest.json under this directory\n\
       --initial-wait <ms>   Wait after opening before capture (with --url default: 4000)\n\
       --viewport <WxH>      Temporarily resize the viewport (default: unchanged)\n\
       --asset-wait <ms>     Per-frame visible-asset timeout (default: 500)\n\
       --tail-frames <n>     Extra wheel/capture frames after the scroll boundary (default: 8)\n\
       --preload-assets      Run an optional wheel preflight (off by default)\n\
       --no-overview         Skip the single compact overview image\n\
       --hide-cookie-banners Temporarily mask a cookie banner, without consenting\n\
       --keep-cookie-banners Keep banners visible (default; overrides masking)\n\
       --distance <px>       Wheel distance per step (default: 80)\n\
       --steps <n>           Maximum wheel steps (default: 256)\n\
       --delay <ms>          Settle time after each wheel event (default: 80)\n\
       --columns <n>         Contact-sheet columns (default: 3)\n\
       --frames-per-sheet <n> Split long captures across numbered sheets (default: 12)\n\
       --frame-format <fmt>  png or jpeg (default: jpeg)\n\
       --frame-quality <n>   JPEG quality, 1-100 (default: 85)\n\
       --direction <dir>     down or up (default: down)\n\
       --selector <css>      Position the mouse over a nested scroll region\n\
       --start-top           Move a scrollable document to the top first\n\
       --reload              Reload before capture\n\
       --force-reveal-hidden Force a hidden app shell and gated text above a stuck loader\n\
       --no-sync-viewport    Keep the current viewport\n\
       --no-labels           Do not add per-frame labels\n\
       --no-frames           Delete individual frames after composing the sheet\n\
       --frame-dir <path>    Override the individual-frame directory\n\n\
     Aliases: scroll-packed-snapshot, scroll-snapshot, scrollshot\n"
        .to_string()
}

pub fn skills_usage() -> String {
    format!(
        "skill usage:\n  agentfox skill list\n  agentfox skill get SECTION\n  agentfox skill full\n  agentfox skills list\n  agentfox skills get SECTION\n  agentfox skills full\nsections: {}\n",
        crate::skill::SKILL_SECTIONS.join(", ")
    )
}

fn format_skill(value: &Value, options: &GlobalOptions) -> String {
    if options.json_output {
        return json_dumps(value) + "\n";
    }
    if let Some(text) = value.get("text").and_then(Value::as_str) {
        let next = value
            .get("next")
            .and_then(Value::as_str)
            .map(|section| format!("\n\nNext: agentfox skill get {section}"))
            .unwrap_or_default();
        return format!("{text}{next}\n");
    }
    format!(
        "AgentFox CLI skill pages: {}\nStart: agentfox skill get core\n",
        crate::skill::SKILL_SECTIONS.join(", ")
    )
}

fn cli_skill(action: &str, section: Option<&str>) -> Result<Value, DaemonError> {
    crate::skill::skill_response(crate::skill::SkillSurface::Cli, action, section)
        .map_err(bad_request)
}

fn skills_command(args: &[String], options: &GlobalOptions) -> Result<String, DaemonError> {
    let (action, section) = match args {
        [] => ("list", None),
        [action] if matches!(action.as_str(), "list" | "full") => (action.as_str(), None),
        [action, name] if action == "get" && name == "agentfox" => ("list", None),
        [action, section] if action == "get" => ("get", Some(section.as_str())),
        _ => return Err(bad_request(skills_usage().trim_end())),
    };
    Ok(format_skill(&cli_skill(action, section)?, options))
}

fn skill_command(args: &[String], options: &GlobalOptions) -> Result<String, DaemonError> {
    let (action, section) = match args {
        [] => ("list", None),
        [action] if matches!(action.as_str(), "list" | "show") => ("list", None),
        [action] if action == "full" => ("full", None),
        [action, section] if action == "get" => ("get", Some(section.as_str())),
        [section] if crate::skill::SKILL_SECTIONS.contains(&section.as_str()) => {
            ("get", Some(section.as_str()))
        }
        _ => return Err(bad_request(skills_usage().trim_end())),
    };
    Ok(format_skill(&cli_skill(action, section)?, options))
}

fn events_command(
    args: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    let action = args.first().map(String::as_str).unwrap_or("read");
    if !matches!(action, "read" | "wait" | "follow") {
        return Err(bad_request(
            "Use `agentfox help events` for read, wait, or follow",
        ));
    }
    let mut session = options.session.clone();
    let mut format = "ndjson".to_string();
    let mut kinds = Vec::new();
    let mut origins = Vec::new();
    let mut after = None;
    let mut index = usize::from(!args.is_empty());
    let mut payload = json!({"action":action});
    while index < args.len() {
        let flag = &args[index];
        if !(matches!(
            flag.as_str(),
            "--session" | "--kind" | "--origin" | "--after"
        ) || (action == "follow" && flag == "--format")
            || (action != "follow" && matches!(flag.as_str(), "--limit" | "--stream-id"))
            || (action == "wait" && flag == "--wait-ms"))
        {
            return Err(bad_request(format!("unknown events argument {flag:?}")));
        }
        index += 1;
        let value = args
            .get(index)
            .ok_or_else(|| bad_request(format!("{flag} requires a value")))?;
        match flag.as_str() {
            "--session" => session = value.clone(),
            "--format" => format = value.clone(),
            "--kind" => kinds.push(value.clone()),
            "--origin" => origins.push(value.clone()),
            "--stream-id" => payload["stream_id"] = json!(value),
            "--limit" | "--wait-ms" => {
                let n = value
                    .parse::<u64>()
                    .map_err(|_| bad_request(format!("{flag} requires an unsigned integer")))?;
                payload[if flag == "--limit" {
                    "limit"
                } else {
                    "wait_ms"
                }] = json!(n);
            }
            _ => {
                let value = value
                    .parse::<u64>()
                    .map_err(|_| bad_request("events --after requires an unsigned event ID"))?;
                if after.replace(value).is_some() {
                    return Err(bad_request("events accepts --after only once"));
                }
            }
        }
        index += 1;
    }
    crate::capabilities::validate_session_id(&session).map_err(bad_request)?;
    if action != "follow" {
        if let Some(after) = after {
            payload["after"] = json!(after.to_string());
        }
        payload["kinds"] = json!(kinds);
        payload["origins"] = json!(origins);
        crate::capabilities::prepare_native_invocation("events", &payload).map_err(bad_request)?;
        let result = client
            .execute(&session, "events", &payload)
            .map_err(to_daemon_error)?;
        return Ok(format_cli_result(options, "events", &result));
    }
    if format != "ndjson" {
        return Err(bad_request(
            "events --format currently supports only ndjson",
        ));
    }
    client
        .follow_events_ndjson(&session, &kinds, &origins, after)
        .map_err(to_daemon_error)?;
    Ok(String::new())
}

fn tab_resource_command(
    args: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    let action = args.first().map(String::as_str).unwrap_or("status");
    let mut payload = json!({"action":action});
    let mut args = args.iter().skip(1);
    while let Some(flag) = args.next() {
        let key = match flag.as_str() {
            "--target" => "target",
            "--resource" => "resource",
            "--frozen" => "frozen",
            _ => return Err(bad_request("Use `agentfox help tab-resource` for syntax")),
        };
        if payload.get(key).is_some() {
            return Err(bad_request(format!("duplicate flag {flag}")));
        }
        let value = args
            .next()
            .ok_or_else(|| bad_request(format!("{flag} requires a value")))?;
        payload[key] = if key == "frozen" {
            json!(value
                .parse::<bool>()
                .map_err(|_| bad_request("--frozen requires true or false"))?)
        } else {
            json!(value)
        };
    }
    crate::capabilities::prepare_native_invocation("tab-resource", &payload)
        .map_err(bad_request)?;
    execute_and_format(client, options, "tab-resource", &payload, None)
}

fn help_command(args: &[String], options: &GlobalOptions) -> Result<String, DaemonError> {
    if args.len() > 2
        || (args.len() == 2 && !crate::capabilities::valid_help_action(&args[0], &args[1]))
    {
        return Err(bad_request(
            "help accepts COMMAND and an optional valid ACTION",
        ));
    }
    let docs = crate::capabilities::help(args);
    Ok(if options.json_output {
        json_dumps(&json!({"success": true, "path": args, "text": docs})) + "\n"
    } else {
        docs
    })
}

// ---------------------------------------------------------------------------
// global option parsing
// ---------------------------------------------------------------------------

fn has_launch_identity(options: &Value) -> bool {
    options.get("account").is_some() || options.get("user_data_dir").is_some()
}

fn set_launch_identity(options: &mut Value, name: &str, value: Value) -> Result<(), DaemonError> {
    if has_launch_identity(options) {
        return Err(bad_request(
            "choose only one of --account, --profile, --restore, or a launch-options identity",
        ));
    }
    options[name] = value;
    Ok(())
}

pub fn parse_global(
    args: &[String],
    config: &DaemonConfig,
) -> Result<(GlobalOptions, Vec<String>, DaemonConfig), DaemonError> {
    let mut options = GlobalOptions {
        session: std::env::var("AGENTFOX_SESSION").unwrap_or_else(|_| "default".into()),
        launch_options: json!({}),
        context_options: json!({}),
        ..Default::default()
    };
    let mut remaining: Vec<String> = args.to_vec();
    let mut overrides: HashMap<String, Option<Value>> = HashMap::new();
    let mut state_dir_override: Option<PathBuf> = None;
    let mut proxy_password_stdin = false;

    while let Some(flag) = remaining.first().cloned() {
        if !flag.starts_with('-') {
            break;
        }
        remaining.remove(0);
        match flag.as_str() {
            "-h" | "--help" => {
                print_usage();
                std::process::exit(0);
            }
            "--session" => options.session = take_value(&mut remaining, &flag)?,
            "--json" => options.json_output = true,
            "--headed" => {
                options.launch_options["headless"] = json!(false);
            }
            "--virtual" => {
                options.launch_options["headless"] = json!("virtual");
            }
            "--headless" => {
                options.launch_options["headless"] = json!(true);
            }
            "--adblock" => {
                let level = take_value(&mut remaining, &flag)?;
                if !matches!(level.as_str(), "off" | "standard" | "aggressive") {
                    return Err(bad_request(
                        "--adblock expects off, standard, or aggressive",
                    ));
                }
                options.launch_options["adblock"] = json!(level);
            }
            "--web-push" => {
                options.launch_options["web_push"] = json!(true);
            }
            "--engine-transport" => {
                let transport = take_value(&mut remaining, &flag)?;
                if !matches!(transport.as_str(), "pipe" | "websocket") {
                    return Err(bad_request("--engine-transport must be pipe or websocket"));
                }
                options.launch_options["engine_transport"] = json!(transport);
            }
            "--bidi-port" => {
                let value = take_value(&mut remaining, &flag)?;
                let port = value
                    .parse::<u16>()
                    .map_err(|_| bad_request("--bidi-port must be an integer from 0 to 65535"))?;
                options.launch_options["bidi_port"] = json!(port);
            }
            "--debug" => options.debug = true,
            "--host" => {
                overrides.insert(
                    "host".into(),
                    Some(json!(take_value(&mut remaining, &flag)?)),
                );
            }
            "--port" => {
                let value = take_value(&mut remaining, &flag)?;
                let port = value
                    .parse::<u16>()
                    .map_err(|_| bad_request("--port must be an integer"))?;
                overrides.insert("port".into(), Some(json!(port)));
            }
            "--api-token" => {
                overrides.insert(
                    "api_token".into(),
                    Some(json!(take_value(&mut remaining, &flag)?)),
                );
            }
            "--namespace" => {
                let name = take_value(&mut remaining, &flag)?;
                state_dir_override = Some(config.state_dir.join(name));
            }
            "--idle-timeout" => {
                let value = take_value(&mut remaining, &flag)?;
                let seconds = parse_seconds(Some(&value)).map_err(|e| bad_request(e.0))?;
                overrides.insert("idle_timeout_seconds".into(), seconds.map(|s| json!(s)));
            }
            "--allow-unsafe-network" => {
                overrides.insert("allow_unsafe_network".into(), Some(json!(true)));
            }
            "--proxy" | "--vpn" | "--timezone" | "--locale" | "--accept-languages"
            | "--geo-consistency" => {
                let key = flag.trim_start_matches("--").replace('-', "_");
                options.launch_options[key.as_str()] = json!(take_value(&mut remaining, &flag)?);
            }
            "--proxy-password-stdin" => proxy_password_stdin = true,
            "--use-account-network" => {
                options.launch_options["use_account_network"] = json!(true);
            }
            "--persist-network" => {
                options.launch_options["persist_network"] = json!(true);
            }
            "--proxy-bypass" => {
                return Err(bad_request(
                    "--proxy-bypass is not supported; proxy sessions cannot bypass their relay",
                ))
            }
            "--ignore-https-errors" => {
                options.context_options["ignore_https_errors"] = json!(true);
            }
            "--user-agent" => {
                options.context_options["user_agent"] = json!(take_value(&mut remaining, &flag)?);
            }
            "--headers" => {
                let raw = take_value(&mut remaining, &flag)?;
                let headers: Value = serde_json::from_str(&raw)
                    .map_err(|_| bad_request("--headers must be a JSON object"))?;
                if !headers.is_object() {
                    return Err(bad_request("--headers must be a JSON object"));
                }
                options.context_options["extra_http_headers"] = headers;
            }
            "--launch-options" | "--context-options" => {
                let raw = take_value(&mut remaining, &flag)?;
                let value: Value = serde_json::from_str(&raw)
                    .map_err(|_| bad_request(format!("{flag} must be a JSON object")))?;
                if !value.is_object() {
                    return Err(bad_request(format!("{flag} must be a JSON object")));
                }
                if flag == "--launch-options" {
                    if has_launch_identity(&options.launch_options) && has_launch_identity(&value) {
                        return Err(bad_request("launch identity may be supplied only once"));
                    }
                    options
                        .launch_options
                        .as_object_mut()
                        .expect("launch object")
                        .extend(value.as_object().expect("validated launch object").clone());
                } else {
                    options.context_options = value;
                }
            }
            "--account" => {
                let account = take_value(&mut remaining, &flag)?;
                set_launch_identity(&mut options.launch_options, "account", json!(account))?;
            }
            "--profile" => {
                let profile = take_value(&mut remaining, &flag)?;
                set_launch_identity(&mut options.launch_options, "user_data_dir", json!(profile))?;
            }
            "--restore" => {
                let mut account = options.session.clone();
                if let Some(next) = remaining.first() {
                    if !next.starts_with('-')
                        && next != "adblock"
                        && !KNOWN_COMMANDS.contains(&next.as_str())
                    {
                        account = remaining.remove(0);
                    }
                }
                set_launch_identity(&mut options.launch_options, "account", json!(account))?;
            }
            "--state" => {
                options.context_options["storage_state"] =
                    json!(take_value(&mut remaining, &flag)?);
            }
            "--color-scheme" => {
                options.context_options["color_scheme"] = json!(take_value(&mut remaining, &flag)?);
            }
            "--download-path" => {
                options.context_options["accept_downloads"] = json!(true);
                options.launch_options["downloads_path"] =
                    json!(take_value(&mut remaining, &flag)?);
            }
            "--executable-path" => {
                options.launch_options["executable_path"] =
                    json!(take_value(&mut remaining, &flag)?);
            }
            "--cdp" | "--provider" | "--engine" => {
                return Err(unsupported(format!(
                    "{flag} is not compatible with AgentFox WebDriver BiDi"
                )));
            }
            "--auto-connect" => {
                return Err(unsupported(
                    "--auto-connect is Chrome/CDP-specific and is not compatible with AgentFox",
                ));
            }
            _ => return Err(bad_request(format!("Unknown global option {flag}"))),
        }
    }

    crate::net::cli_proxy_password(&mut options.launch_options, proxy_password_stdin)
        .map_err(bad_request)?;
    if options.launch_options.get("account").is_some()
        && options.launch_options.get("user_data_dir").is_some()
    {
        return Err(bad_request("account and profile are mutually exclusive"));
    }
    if let Some(account) = options.launch_options.get("account") {
        crate::capabilities::validate_account_name(
            account
                .as_str()
                .ok_or_else(|| bad_request("account must be a string"))?,
        )
        .map_err(bad_request)?;
    }
    if let Some(profile) = options.launch_options.get("user_data_dir") {
        let profile = profile
            .as_str()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| bad_request("profile must be a nonempty path"))?;
        options.launch_options["user_data_dir"] = json!(crate::bidi::secure_profile_path(
            PathBuf::from(profile).as_path()
        )
        .map_err(bad_request)?);
    }
    if native_backend_selected() {
        crate::capabilities::validate_session_id(&options.session).map_err(bad_request)?;
    }
    if let Some(dir) = state_dir_override {
        overrides.insert("state_dir".into(), Some(json!(dir.to_string_lossy())));
    }
    let config = crate::config::with_overrides(config, &overrides).map_err(|e| bad_request(e.0))?;
    Ok((options, remaining, config))
}

fn take_value(args: &mut Vec<String>, flag: &str) -> Result<String, DaemonError> {
    if args.is_empty() {
        return Err(bad_request(format!("{flag} requires a value")));
    }
    Ok(args.remove(0))
}

fn first_arg(args: &[String], command: &str) -> Result<(String, Vec<String>), DaemonError> {
    if args.is_empty() {
        return Err(bad_request(format!("{command} requires an argument")));
    }
    Ok((args[0].clone(), args[1..].to_vec()))
}

fn flag_value(args: &[String], flag: &str) -> Result<Option<String>, DaemonError> {
    if let Some(pos) = args.iter().position(|a| a == flag) {
        if pos + 1 >= args.len() {
            return Err(bad_request(format!("{flag} requires a value")));
        }
        return Ok(Some(args[pos + 1].clone()));
    }
    Ok(None)
}

fn parse_action_flags(
    args: &[String],
    mut payload: Value,
    allow_new_tab: bool,
    allow_selector: bool,
) -> Result<Value, DaemonError> {
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--timeout" => {
                if payload.get("timeout_ms").is_some() {
                    return Err(bad_request("--timeout may be supplied only once"));
                }
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| bad_request("--timeout requires a value"))?;
                payload["timeout_ms"] = json!(value
                    .parse::<i64>()
                    .map_err(|_| bad_request("--timeout must be an integer"))?);
            }
            "--new-tab" if allow_new_tab => payload["new_tab"] = json!(true),
            "--selector" if allow_selector => {
                index += 1;
                payload["selector"] = json!(args
                    .get(index)
                    .ok_or_else(|| bad_request("--selector requires a value"))?);
            }
            value => return Err(bad_request(format!("Unknown command argument {value:?}"))),
        }
        index += 1;
    }
    Ok(payload)
}

fn require_no_args(args: &[String], command: &str) -> Result<(), DaemonError> {
    if args.is_empty() {
        Ok(())
    } else {
        Err(bad_request(format!("{command} takes no arguments")))
    }
}

// ---------------------------------------------------------------------------
// per-command parsers
// ---------------------------------------------------------------------------

fn parse_snapshot_args(args: &[String]) -> Result<(Value, bool), DaemonError> {
    let mut payload = json!({});
    let mut json_output = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-i" | "--interactive" => payload["interactive"] = json!(true),
            "-u" | "--urls" => payload["urls"] = json!(true),
            "-c" | "--compact" => payload["compact"] = json!(true),
            "--all-frames" => payload["all_frames"] = json!(true),
            "--deep" => payload["deep"] = json!(true),
            "--json" => json_output = true,
            "-d" | "--depth" => {
                return Err(bad_request(
                    "snapshot depth is unsupported; use inspect --depth",
                ));
            }
            "-s" | "--selector" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| bad_request("--selector requires a value"))?;
                payload["selector"] = json!(value);
            }
            other => return Err(bad_request(format!("Unknown snapshot option {other}"))),
        }
        index += 1;
    }
    Ok((payload, json_output))
}

fn parse_scroll_args(args: &[String]) -> Result<Value, DaemonError> {
    if args.is_empty() {
        return Err(bad_request(
            "scroll requires <direction> [px | --notches N] [--device mouse|touchpad]",
        ));
    }
    let mut payload = json!({"direction": args[0]});
    let mut index = 1;
    let mut amount_seen = false;
    while index < args.len() {
        match args[index].as_str() {
            option @ ("--selector" | "--device" | "--notches") => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| bad_request(format!("{option} requires a value")))?;
                let key = &option[2..];
                if payload.get(key).is_some() {
                    return Err(bad_request(format!("duplicate {option}")));
                }
                payload[key] = if key == "notches" {
                    json!(value
                        .parse::<u64>()
                        .map_err(|_| bad_request("notches must be a positive integer"))?)
                } else {
                    json!(value)
                };
            }
            value if !amount_seen => {
                payload["amount"] = json!(value
                    .parse::<i64>()
                    .map_err(|_| bad_request("amount must be an integer"))?);
                amount_seen = true;
            }
            value => return Err(bad_request(format!("Unknown scroll argument {value:?}"))),
        }
        index += 1;
    }
    if amount_seen && payload.get("notches").is_some() {
        return Err(bad_request("specify either a pixel amount or --notches"));
    }
    Ok(payload)
}

fn parse_mouse_args(args: &[String]) -> Result<Value, DaemonError> {
    if args.is_empty() {
        return Err(bad_request("mouse requires move|down|up|wheel"));
    }
    let action = args[0].clone();
    let mut payload = json!({"action": action});
    match action.as_str() {
        "move" => {
            if args.len() != 3 {
                return Err(bad_request("mouse move requires exactly <x> <y>"));
            }
            payload["x"] = json!(args[1]
                .parse::<i64>()
                .map_err(|_| bad_request("x must be an integer"))?);
            payload["y"] = json!(args[2]
                .parse::<i64>()
                .map_err(|_| bad_request("y must be an integer"))?);
        }
        "down" | "up" => {
            if args.len() > 2 {
                return Err(bad_request(format!(
                    "mouse {action} accepts at most one button"
                )));
            }
            if args.len() == 2 {
                payload["button"] = json!(args[1]);
            }
        }
        "wheel" => {
            if !(2..=3).contains(&args.len()) {
                return Err(bad_request("mouse wheel requires <dy> [dx]"));
            }
            payload["dy"] = json!(args[1]
                .parse::<f64>()
                .map_err(|_| bad_request("dy must be a number"))?);
            if args.len() > 2 {
                payload["dx"] = json!(args[2]
                    .parse::<f64>()
                    .map_err(|_| bad_request("dx must be a number"))?);
            } else {
                payload["dx"] = json!(0.0);
            }
        }
        other => return Err(bad_request(format!("Unknown mouse action {other}"))),
    }
    Ok(payload)
}

fn parse_wait_args(args: &[String]) -> Result<Value, DaemonError> {
    let mut payload = json!({});
    let mut positional: Vec<String> = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--text" | "--url" | "--load" | "--fn" | "--state" => {
                let key = args[index].trim_start_matches("--");
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| bad_request(format!("{} requires a value", args[index - 1])))?;
                payload[key] = json!(value);
            }
            "--timeout" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| bad_request("--timeout requires a value"))?;
                payload["timeout_ms"] = json!(value
                    .parse::<i64>()
                    .map_err(|_| bad_request("--timeout must be an integer"))?);
            }
            "--download" => {
                return Err(unsupported(
                    "wait --download is not implemented; use `agentfox download wait`",
                ))
            }
            other if other.starts_with('-') => {
                return Err(bad_request(format!("Unknown wait option {other}")))
            }
            other => positional.push(other.to_string()),
        }
        index += 1;
    }
    if positional.len() > 1 {
        return Err(bad_request("wait accepts at most one positional value"));
    }
    if let Some(first) = positional.first() {
        if first.chars().all(|c| c.is_ascii_digit()) {
            payload["ms"] = json!(first
                .parse::<i64>()
                .map_err(|_| bad_request("ms must be an integer"))?);
        } else {
            payload["selector"] = json!(first);
        }
    }
    Ok(payload)
}

fn parse_find_args(args: &[String]) -> Result<Value, DaemonError> {
    if args.len() < 3 {
        return Err(bad_request("find requires <kind> <query> <action> [value]"));
    }
    let mut payload = json!({"kind": args[0], "query": args[1], "action": args[2]});
    let mut rest: Vec<String> = args[3..].to_vec();
    let action = payload["action"].as_str().unwrap_or("").to_string();
    if action == "fill" || action == "type" {
        if rest.is_empty() {
            return Err(bad_request(format!("find {action} requires a value")));
        }
        payload["value"] = json!(rest.remove(0));
    }
    let mut index = 0;
    while index < rest.len() {
        match rest[index].as_str() {
            "--name" => {
                index += 1;
                let value = rest
                    .get(index)
                    .ok_or_else(|| bad_request("--name requires a value"))?;
                payload["name"] = json!(value);
            }
            "--exact" => payload["exact"] = json!(true),
            "--all-frames" => payload["all_frames"] = json!(true),
            "--deep" => payload["deep"] = json!(true),
            other => return Err(bad_request(format!("Unknown find option {other}"))),
        }
        index += 1;
    }
    Ok(payload)
}

pub(crate) mod adblock;
mod browser_access;
mod capture;
mod session;
mod state;

use browser_access::*;
use capture::*;
use session::*;
use state::*;

pub fn run_command(
    argv: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    let Some(command) = argv.first() else {
        return Err(bad_request("no command given"));
    };
    let requested_command = command.as_str();
    let args = &argv[1..];
    let command = requested_command;
    let opening = matches!(command, "open" | "goto" | "navigate" | "command")
        || (command == "session" && args.first().is_some_and(|action| action == "open"))
        || (matches!(
            command,
            "website-scroll-snapshot" | "scroll-packed-snapshot" | "scroll-snapshot" | "scrollshot"
        ) && args.iter().any(|arg| arg == "--url"));
    if has_launch_identity(&options.launch_options) && !opening {
        return Err(bad_request("account/profile options are only for opening a session; use --session NAME to select a running browser"));
    }

    if !opening
        && crate::net::OPTIONS
            .iter()
            .any(|key| options.launch_options.get(*key).is_some())
    {
        return Err(bad_request(
            "network launch options are only for opening a session",
        ));
    }

    if let Some((_, message)) = UNSUPPORTED_COMMANDS
        .iter()
        .find(|(name, _)| name == &command)
    {
        return Err(unsupported(*message));
    }
    if command == "version" {
        if !args.is_empty() {
            return Err(bad_request("version accepts no arguments"));
        }
        let value = json!({
            "success": true,
            "name": "agentfox",
            "version": env!("CARGO_PKG_VERSION"),
            "buildId": &client.config.build_id,
            "backend": "native-bidi-v2",
            "engine": std::env::var("AGENTFOX_ENGINE_BROWSER").ok(),
        });
        return Ok(if options.json_output {
            json_dumps(&value) + "\n"
        } else {
            format!(
                "agentfox {} (build {})\n",
                env!("CARGO_PKG_VERSION"),
                client.config.build_id
            )
        });
    }
    if command == "skill" {
        return skill_command(args, options);
    }
    if command == "skills" {
        return skills_command(args, options);
    }
    if command == "help" {
        return help_command(args, options);
    }
    if command == "events" {
        return events_command(args, options, client);
    }
    if command == "identity" {
        return identity_command(args, options, client);
    }
    let command = match command {
        "goto" | "navigate" => "open",
        other => other,
    };
    match command {
        "command" => {
            let Some(daemon_command) = args.first().filter(|value| !value.is_empty()) else {
                return Err(bad_request(
                    "command requires <daemon-command> [JSON-object-payload]",
                ));
            };
            if !crate::capabilities::is_native_command(daemon_command) {
                return Err(bad_request(format!(
                    "unknown registered daemon command {daemon_command:?}"
                )));
            }
            if args.len() > 2 {
                return Err(bad_request(
                    "command accepts one daemon command and one optional JSON object",
                ));
            }
            let mut payload = match args.get(1) {
                Some(value) => serde_json::from_str::<Value>(value)
                    .map_err(|_| bad_request("command payload must be a JSON object"))?,
                None => json!({}),
            };
            if !payload.is_object() {
                return Err(bad_request("command payload must be a JSON object"));
            }
            if !options.launch_options.as_object().is_none_or(Map::is_empty) {
                if payload.get("launch_options").is_some() {
                    return Err(bad_request(
                        "supply launch options in global flags or command JSON, not both",
                    ));
                }
                payload = with_session_options(options, payload);
            }
            validate_generic_command_payload(daemon_command, &payload, native_backend_selected())?;
            execute_and_format(client, options, daemon_command, &payload, None)
        }
        "open" => {
            let mut payload = json!({});
            let mut url = None;
            let mut index = 0;
            while index < args.len() {
                match args[index].as_str() {
                    "--observe" => {
                        index += 1;
                        let value = args.get(index).ok_or_else(|| {
                            bad_request("--observe requires a comma-separated value")
                        })?;
                        let mut observe = Map::new();
                        for observer in value.split(',').filter(|value| !value.is_empty()) {
                            if !matches!(observer, "network" | "console" | "errors") {
                                return Err(bad_request(
                                    "--observe supports network,console,errors",
                                ));
                            }
                            observe.insert(observer.into(), json!(true));
                        }
                        if observe.is_empty() {
                            return Err(bad_request("--observe requires at least one observer"));
                        }
                        payload["observe"] = Value::Object(observe);
                    }
                    "--return-snapshot" => {
                        index += 1;
                        let value = args.get(index).ok_or_else(|| {
                            bad_request("--return-snapshot requires interactive or full")
                        })?;
                        if !matches!(value.as_str(), "interactive" | "full") {
                            return Err(bad_request(
                                "--return-snapshot requires interactive or full",
                            ));
                        }
                        payload["return"] = json!({"snapshot":value});
                    }
                    value if value.starts_with('-') => {
                        return Err(bad_request(format!("unknown open option {value:?}")))
                    }
                    value if url.is_none() => url = Some(value.to_string()),
                    _ => return Err(bad_request(format!("{requested_command} accepts one URL"))),
                }
                index += 1;
            }
            if matches!(requested_command, "goto" | "navigate") && url.is_none() {
                return Err(bad_request(format!("{requested_command} requires a URL")));
            }
            if let Some(url) = url {
                payload["url"] = json!(url);
            }
            payload = with_session_options(options, payload);
            let result = client
                .execute(&options.session, "open", &payload)
                .map_err(to_daemon_error)?;
            Ok(format_cli_result(options, "open", &result))
        }
        "read" => read_command(args, options, client),
        "snapshot" => {
            let (payload, json_output) = parse_snapshot_args(args)?;
            let local = with_json(options, json_output);
            execute_and_format(client, &local, "snapshot", &payload, None)
        }
        "click" | "dblclick" | "hover" | "focus" | "check" | "uncheck" | "scrollintoview" => {
            let (selector, rest) = first_arg(args, command)?;
            let payload = parse_action_flags(
                &rest,
                json!({"selector": selector}),
                command == "click",
                false,
            )?;
            let result = client
                .execute(&options.session, command, &payload)
                .map_err(to_daemon_error)?;
            Ok(format_cli_result(options, command, &result))
        }
        "fill" | "type" => {
            if args.len() < 2 {
                return Err(bad_request(format!("{command} requires <selector> <text>")));
            }
            let payload = parse_action_flags(
                &args[2..],
                json!({"selector": args[0], "text": args[1]}),
                false,
                false,
            )?;
            let result = client
                .execute(&options.session, command, &payload)
                .map_err(to_daemon_error)?;
            Ok(format_cli_result(options, command, &result))
        }
        "press" | "key" => {
            if args.is_empty() {
                return Err(bad_request("press requires <key>"));
            }
            let payload = parse_action_flags(&args[1..], json!({"key": args[0]}), false, true)?;
            let result = client
                .execute(&options.session, "press", &payload)
                .map_err(to_daemon_error)?;
            Ok(format_cli_result(options, "press", &result))
        }
        "keyboard" => {
            if args.len() != 2 || (args[0] != "type" && args[0] != "inserttext") {
                return Err(bad_request("keyboard requires type|inserttext <text>"));
            }
            let result = client
                .execute(
                    &options.session,
                    "keyboard",
                    &json!({"action": args[0], "text": args[1]}),
                )
                .map_err(to_daemon_error)?;
            Ok(format_cli_result(options, "keyboard", &result))
        }
        "keydown" | "keyup" => {
            if args.len() != 1 {
                return Err(bad_request(format!("{command} requires exactly one key")));
            }
            let key = args[0].clone();
            let result = client
                .execute(&options.session, command, &json!({"key": key}))
                .map_err(to_daemon_error)?;
            Ok(format_cli_result(options, command, &result))
        }
        "select" => {
            if args.len() < 2 {
                return Err(bad_request(
                    "select requires <selector> and at least one value",
                ));
            }
            let values: Vec<Value> = args[1..].iter().map(|v| json!(v)).collect();
            let result = client
                .execute(
                    &options.session,
                    "select",
                    &json!({"selector": args[0], "values": values}),
                )
                .map_err(to_daemon_error)?;
            Ok(format_cli_result(options, "select", &result))
        }
        "upload" => {
            if args.len() < 2 {
                return Err(bad_request(
                    "upload requires <selector> and at least one file",
                ));
            }
            let files: Vec<Value> = args[1..].iter().map(|v| json!(v)).collect();
            let result = client
                .execute(
                    &options.session,
                    "upload",
                    &json!({"selector": args[0], "files": files}),
                )
                .map_err(to_daemon_error)?;
            Ok(format_cli_result(options, "upload", &result))
        }
        "scroll" => {
            let payload = parse_scroll_args(args)?;
            let result = client
                .execute(&options.session, "scroll", &payload)
                .map_err(to_daemon_error)?;
            Ok(format_cli_result(options, "scroll", &result))
        }
        "drag" => {
            if args.len() != 2 {
                return Err(bad_request("drag requires <source> <target>"));
            }
            let result = client
                .execute(
                    &options.session,
                    "drag",
                    &json!({"source": args[0], "target": args[1]}),
                )
                .map_err(to_daemon_error)?;
            Ok(format_cli_result(options, "drag", &result))
        }
        "mouse" => {
            let payload = parse_mouse_args(args)?;
            let result = client
                .execute(&options.session, "mouse", &payload)
                .map_err(to_daemon_error)?;
            Ok(format_cli_result(options, "mouse", &result))
        }
        "screenshot" => screenshot_command(args, options, client),
        "website-scroll-snapshot" | "scroll-packed-snapshot" | "scroll-snapshot" | "scrollshot" => {
            website_scroll_snapshot_command(args, options, client)
        }
        "pdf" => {
            if args.len() != 1 {
                return Err(bad_request("pdf requires exactly one path"));
            }
            let path = args[0].clone();
            let result = client
                .execute(&options.session, "pdf", &json!({"path": path}))
                .map_err(to_daemon_error)?;
            Ok(format_cli_result(options, "pdf", &result))
        }
        "eval" => eval_command(args, options, client),
        "get" => get_command(args, options, client),
        "find" => {
            let payload = parse_find_args(args)?;
            let result = client
                .execute(&options.session, "find", &payload)
                .map_err(to_daemon_error)?;
            Ok(format_cli_result(options, "get", &result))
        }
        "wait" => {
            let payload = parse_wait_args(args)?;
            let result = client
                .execute(&options.session, "wait", &payload)
                .map_err(to_daemon_error)?;
            Ok(format_cli_result(options, "wait", &result))
        }
        "back" | "forward" | "reload" => {
            require_no_args(args, command)?;
            let result = client
                .execute(&options.session, command, &json!({}))
                .map_err(to_daemon_error)?;
            Ok(format_cli_result(options, command, &result))
        }
        "tab" => tab_command(args, options, client),
        "tab-resource" => tab_resource_command(args, options, client),
        "frame" => {
            if args.len() != 1 {
                return Err(bad_request("frame requires exactly one target"));
            }
            let target = args[0].clone();
            let result = client
                .execute(&options.session, "frame", &json!({"target": target}))
                .map_err(to_daemon_error)?;
            Ok(format_cli_result(options, "frame", &result))
        }
        "dialog" => dialog_command(args, options, client),
        "inspect" => inspect_command(args, options, client),
        "dom" => dom_command(args, options, client),
        "runtime" => runtime_command(args, options, client),
        "debug" => debug_command(args, options, client),
        "debuggee-status" => {
            if !args.is_empty() {
                return Err(bad_request("debuggee-status takes no arguments"));
            }
            execute_and_format(client, options, "debuggee-status", &json!({}), Some("get"))
        }
        "adblock" => adblock::command(args, options, client),
        "network" | "console" | "errors" => journal_command(command, args, options, client),
        "download" | "downloads" | "clipboard" | "permissions" | "browsing-data" => {
            browser_access_command(command, args, options, client)
        }
        "cookies" => cookies_command(args, options, client),
        "storage" => storage_command(args, options, client),
        "set" => set_command(args, options, client),
        "session" => session_command(args, options, client),
        "net" if args == ["check"] => session_command(&["net-check".into()], options, client),
        "net" => Err(bad_request("usage: agentfox net check")),
        "close" => close_command(args, options, client),
        "batch" => batch_command(args, options, client),
        "doctor" => {
            require_no_args(args, command)?;
            if !client.health() {
                return Err(DaemonError::new(
                    503,
                    "daemon_unavailable",
                    format!("daemon is not running at {}", client.base_url),
                ));
            }
            if options.json_output {
                Ok(json_dumps(
                    &json!({"success": true, "daemon": {"healthy": true, "url": client.base_url}}),
                ) + "\n")
            } else {
                Ok(format!("daemon: healthy ({})\n", client.base_url))
            }
        }
        other => Err(bad_request(format!("Unknown command {other:?}"))),
    }
}

fn format_cli_result(options: &GlobalOptions, command: &str, result: &Value) -> String {
    if options.json_output {
        json_dumps(result) + "\n"
    } else {
        format_result(command, result)
    }
}

fn execute_and_format(
    client: &DaemonClient,
    options: &GlobalOptions,
    command: &str,
    payload: &Value,
    format_command: Option<&str>,
) -> Result<String, DaemonError> {
    let result = client
        .execute(&options.session, command, payload)
        .map_err(to_daemon_error)?;
    Ok(format_cli_result(
        options,
        format_command.unwrap_or(command),
        &result,
    ))
}

fn with_session_options(options: &GlobalOptions, mut payload: Value) -> Value {
    if options.launch_options.is_object() && !options.launch_options.as_object().unwrap().is_empty()
    {
        payload["launch_options"] = options.launch_options.clone();
    }
    if options.context_options.is_object()
        && !options.context_options.as_object().unwrap().is_empty()
    {
        payload["context_options"] = options.context_options.clone();
    }
    payload
}

fn with_json(options: &GlobalOptions, enabled: bool) -> GlobalOptions {
    if !enabled {
        return options.clone();
    }
    GlobalOptions {
        session: options.session.clone(),
        json_output: true,
        debug: options.debug,
        launch_options: options.launch_options.clone(),
        context_options: options.context_options.clone(),
    }
}

#[cfg(test)]
mod tests;
