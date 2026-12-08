#![recursion_limit = "512"]
// Windows and macOS build only `agentfox embed`; the CLI, daemon and MCP
// server, and what only they use, stay on Linux.
#![cfg_attr(not(target_os = "linux"), allow(dead_code, unused_imports))]

//! AgentFox — native Firefox CLI, daemon, and MCP server.
//!
//! Firefox is controlled directly through AgentFox's inherited WebDriver BiDi
//! pipe; no Node.js, Playwright, geckodriver, or browser TCP listener is used.

mod bidi;
mod browser;
mod capabilities;
#[cfg(target_os = "linux")]
mod cli;
#[cfg(target_os = "linux")]
mod client;
#[cfg(target_os = "linux")]
mod config;
mod embed;
mod errors;
mod events;
mod font5x7;
mod formatting;
#[cfg(target_os = "linux")]
mod mcp;
mod net;
mod page;
#[cfg(target_os = "linux")]
mod reader;
mod resource;
mod scroll;
#[cfg(target_os = "linux")]
mod server;
mod skill;
mod sys;
mod url_tools;

use std::process::ExitCode;

/// On Windows and macOS AgentFox runs only as the browser behind Kanto's panel.
#[cfg(not(target_os = "linux"))]
fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    if args == ["embed"] {
        return embed::run();
    }
    #[cfg(target_os = "macos")]
    if let [command, embedder, engine] = args.as_slice() {
        if command == "engine-watch" {
            return match (embedder.parse(), engine.parse()) {
                (Ok(embedder), Ok(engine)) => bidi::watch_main(embedder, engine),
                _ => ExitCode::FAILURE,
            };
        }
    }
    eprintln!("agentfox: only `agentfox embed` runs on this system");
    ExitCode::FAILURE
}

#[cfg(target_os = "linux")]
fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(result) = net::helper(&args) {
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("agentfox: {error}");
                ExitCode::FAILURE
            }
        };
    }
    let Ok(mut args) = args
        .into_iter()
        .map(std::ffi::OsString::into_string)
        .collect::<Result<Vec<_>, _>>()
    else {
        eprintln!("agentfox: command arguments must be UTF-8");
        return ExitCode::FAILURE;
    };
    if args == ["embed"] {
        return embed::run();
    }
    if args == ["--version"] {
        args[0] = "version".into();
    }
    let json_requested = args.iter().any(|argument| argument == "--json");
    if args.is_empty() {
        print!("{}", capabilities::help(&[]));
        return ExitCode::SUCCESS;
    }
    if args.first().is_some_and(|value| value == "help") {
        let path = &args[1..];
        if path.len() > 2
            || (path.len() == 2 && !capabilities::valid_help_action(&path[0], &path[1]))
        {
            eprintln!("agentfox: help accepts COMMAND and an optional valid ACTION");
            return ExitCode::FAILURE;
        }
        if path.first().is_some_and(|value| value == "adblock") {
            print!("{}", cli::adblock::HELP);
        } else {
            print!("{}", capabilities::help(path));
        }
        return ExitCode::SUCCESS;
    }
    if let Some(help_index) = args
        .iter()
        .position(|value| value == "--help" || value == "-h")
    {
        let command_index = args[..help_index].iter().position(|value| {
            value == "adblock" || capabilities::KNOWN_COMMANDS.contains(&value.as_str())
        });
        let path = command_index
            .map(|index| args[index..help_index].to_vec())
            .unwrap_or_default();
        if path.first().is_some_and(|value| value == "adblock") {
            print!("{}", cli::adblock::HELP);
        } else {
            print!("{}", capabilities::help(&path));
        }
        return ExitCode::SUCCESS;
    }

    if args.first().map(|a| a.as_str()) == Some("bidi-render") {
        let mut browser = None;
        let mut compare = None;
        let mut mode = bidi::RenderMode::NativeHeadless;
        let mut output = None;
        let mut profile = None;
        let mut url = None;
        let mut index = 1;
        while index < args.len() {
            match args[index].as_str() {
                "--compare" | "--mode" | "--output" | "--profile" | "--url" => {
                    let flag = args[index].clone();
                    index += 1;
                    let Some(value) = args.get(index) else {
                        eprintln!("agentfox: {flag} requires a value");
                        return ExitCode::FAILURE;
                    };
                    match flag.as_str() {
                        "--compare" => compare = Some(std::path::PathBuf::from(value)),
                        "--mode" => match bidi::RenderMode::parse(value) {
                            Ok(value) => mode = value,
                            Err(error) => {
                                eprintln!("agentfox: {error}");
                                return ExitCode::FAILURE;
                            }
                        },
                        "--output" => output = Some(std::path::PathBuf::from(value)),
                        "--profile" => profile = Some(std::path::PathBuf::from(value)),
                        _ => url = Some(value.clone()),
                    }
                }
                value if !value.starts_with('-') && browser.is_none() => {
                    browser = Some(value.to_string())
                }
                value => {
                    eprintln!("agentfox: unknown bidi-render argument {value:?}");
                    return ExitCode::FAILURE;
                }
            }
            index += 1;
        }
        let browser = browser.or_else(|| std::env::var("AGENTFOX_ENGINE_BROWSER").ok());
        let (Some(browser), Some(url)) = (browser, url) else {
            eprintln!("agentfox: bidi-render requires a browser and --url");
            return ExitCode::FAILURE;
        };
        return complete_bidi(bidi::render(
            std::path::Path::new(&browser),
            profile.as_deref(),
            &url,
            mode,
            output.as_deref(),
            compare.as_deref(),
        ));
    }

    if args.first().map(|a| a.as_str()) == Some("bidi-raw") {
        let mut browser = None;
        let mut method = None;
        let mut params = None;
        let mut profile = None;
        let mut index = 1;
        while index < args.len() {
            match args[index].as_str() {
                "--method" | "--params" | "--profile" => {
                    let flag = args[index].clone();
                    index += 1;
                    let Some(value) = args.get(index) else {
                        eprintln!("agentfox: {flag} requires a value");
                        return ExitCode::FAILURE;
                    };
                    match flag.as_str() {
                        "--method" => method = Some(value.clone()),
                        "--profile" => profile = Some(std::path::PathBuf::from(value)),
                        _ => match serde_json::from_str::<serde_json::Value>(value) {
                            Ok(value) if value.is_object() => params = Some(value),
                            _ => {
                                eprintln!("agentfox: --params must be a JSON object");
                                return ExitCode::FAILURE;
                            }
                        },
                    }
                }
                value if !value.starts_with('-') && browser.is_none() => {
                    browser = Some(value.to_string())
                }
                value => {
                    eprintln!("agentfox: unknown bidi-raw argument {value:?}");
                    return ExitCode::FAILURE;
                }
            }
            index += 1;
        }
        let browser = browser.or_else(|| std::env::var("AGENTFOX_ENGINE_BROWSER").ok());
        let (Some(browser), Some(method), Some(params)) = (browser, method, params) else {
            eprintln!(
                "agentfox: bidi-raw requires a browser, --method, and object-valued --params"
            );
            return ExitCode::FAILURE;
        };
        return complete_bidi(bidi::raw(
            std::path::Path::new(&browser),
            profile.as_deref(),
            &method,
            params,
        ));
    }

    if args.first().map(|a| a.as_str()) == Some("bidi-inspect") {
        let mut browser = None;
        let mut include_sensitive = false;
        let mut profile = None;
        let mut url = None;
        let mut index = 1;
        while index < args.len() {
            match args[index].as_str() {
                "--include-sensitive" => include_sensitive = true,
                "--profile" | "--url" => {
                    let flag = args[index].clone();
                    index += 1;
                    let Some(value) = args.get(index) else {
                        eprintln!("agentfox: {flag} requires a value");
                        return ExitCode::FAILURE;
                    };
                    if flag == "--profile" {
                        profile = Some(std::path::PathBuf::from(value));
                    } else {
                        url = Some(value.clone());
                    }
                }
                value if !value.starts_with('-') && browser.is_none() => {
                    browser = Some(value.to_string())
                }
                value => {
                    eprintln!("agentfox: unknown bidi-inspect argument {value:?}");
                    return ExitCode::FAILURE;
                }
            }
            index += 1;
        }
        let browser = browser.or_else(|| std::env::var("AGENTFOX_ENGINE_BROWSER").ok());
        let (Some(browser), Some(url)) = (browser, url) else {
            eprintln!("agentfox: bidi-inspect requires a browser and --url");
            return ExitCode::FAILURE;
        };
        return complete_bidi(bidi::inspect(
            std::path::Path::new(&browser),
            profile.as_deref(),
            &url,
            include_sensitive,
        ));
    }

    if args.first().map(|a| a.as_str()) == Some("bidi-probe") {
        let mut browser = None;
        let mut profile = None;
        let mut url = None;
        let mut hold = std::time::Duration::ZERO;
        let mut index = 1;
        while index < args.len() {
            match args[index].as_str() {
                "--profile" | "--url" | "--hold-ms" => {
                    let flag = args[index].clone();
                    index += 1;
                    let Some(value) = args.get(index) else {
                        eprintln!("agentfox: {flag} requires a value");
                        return ExitCode::FAILURE;
                    };
                    match flag.as_str() {
                        "--profile" => profile = Some(std::path::PathBuf::from(value)),
                        "--url" => url = Some(value.clone()),
                        _ => match value.parse::<u64>() {
                            Ok(milliseconds) if milliseconds <= 600_000 => {
                                hold = std::time::Duration::from_millis(milliseconds)
                            }
                            _ => {
                                eprintln!("agentfox: --hold-ms must be between 0 and 600000");
                                return ExitCode::FAILURE;
                            }
                        },
                    }
                }
                value if !value.starts_with('-') && browser.is_none() => {
                    browser = Some(value.to_string())
                }
                value => {
                    eprintln!("agentfox: unknown bidi-probe argument {value:?}");
                    return ExitCode::FAILURE;
                }
            }
            index += 1;
        }
        let browser = browser.or_else(|| std::env::var("AGENTFOX_ENGINE_BROWSER").ok());
        let Some(browser) = browser else {
            eprintln!("agentfox: bidi-probe requires a browser path or AGENTFOX_ENGINE_BROWSER");
            return ExitCode::FAILURE;
        };
        let runtime = match tokio::runtime::Runtime::new() {
            Ok(runtime) => runtime,
            Err(error) => {
                eprintln!("agentfox: create runtime: {error}");
                return ExitCode::FAILURE;
            }
        };
        return match runtime.block_on(bidi::probe(
            std::path::Path::new(&browser),
            profile.as_deref(),
            url.as_deref(),
            hold,
        )) {
            Ok(result) => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&result).unwrap_or_else(|_| result.to_string())
                );
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("agentfox: {error}");
                ExitCode::FAILURE
            }
        };
    }

    let completion_args = if args.first().is_some_and(|value| value == "--json") {
        &args[1..]
    } else {
        &args[..]
    };
    if completion_args
        .first()
        .is_some_and(|value| value == "completion")
    {
        return if completion_args == ["completion", "bash"] {
            let script = capabilities::bash_completion();
            if json_requested {
                println!(
                    "{}",
                    serde_json::json!({"success":true,"shell":"bash","script":script})
                );
            } else {
                print!("{script}");
            }
            ExitCode::SUCCESS
        } else {
            report_error(
                &errors::bad_request("Usage: agentfox [--json] completion bash"),
                json_requested,
            );
            ExitCode::FAILURE
        };
    }
    if args.first().map(|a| a.as_str()) == Some("daemon") {
        return match run_daemon(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("configuration error: {message}");
                ExitCode::FAILURE
            }
        };
    }
    if args.first().map(|a| a.as_str()) == Some("mcp") {
        let config = match config::load_config_from_env() {
            Ok(config) => config,
            Err(e) => {
                eprintln!("agentfox: {e}");
                return ExitCode::FAILURE;
            }
        };
        return match mcp::run_mcp(config) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("agentfox: {e}");
                ExitCode::FAILURE
            }
        };
    }

    let config = match config::load_config_from_env() {
        Ok(config) => config,
        Err(e) => {
            report_error(
                &errors::DaemonError::new(400, "configuration_error", e.to_string()),
                json_requested,
            );
            return ExitCode::FAILURE;
        }
    };
    let (options, command_args, config) = match cli::parse_global(&args, &config) {
        Ok(parsed) => parsed,
        Err(e) => {
            report_error(&e, json_requested);
            return ExitCode::FAILURE;
        }
    };
    if command_args.is_empty() {
        print!("{}", capabilities::help(&[]));
        return ExitCode::SUCCESS;
    }
    let client = client::DaemonClient::new(config);
    match cli::run_command(&command_args, &options, &client) {
        Ok(output) => {
            print!("{output}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            report_error(&e, json_requested || options.json_output);
            ExitCode::FAILURE
        }
    }
}

#[cfg(target_os = "linux")]
fn report_error(error: &errors::DaemonError, json: bool) {
    if json {
        let mut value = error.to_response();
        value["error"]["status"] = serde_json::json!(error.status);
        println!("{value}");
    } else {
        eprintln!("agentfox: {}", error.message);
        if let Some(details) = &error.details {
            eprintln!("{details}");
        }
    }
}

#[cfg(target_os = "linux")]
fn complete_bidi<F>(future: F) -> ExitCode
where
    F: std::future::Future<Output = Result<serde_json::Value, String>>,
{
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("agentfox: create runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(future) {
        Ok(result) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&result).unwrap_or_else(|_| result.to_string())
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("agentfox: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(target_os = "linux")]
fn run_daemon(args: &[String]) -> Result<(), String> {
    let mut host: Option<String> = None;
    let mut port: Option<u16> = None;
    let mut api_token: Option<String> = None;
    let mut state_dir: Option<std::path::PathBuf> = None;
    let mut request_timeout: Option<f64> = None;
    let mut idle_timeout: Option<f64> = None;
    let mut allow_unsafe_network = false;

    let mut index = 0;
    while index < args.len() {
        let flag = args[index].as_str();
        let mut value = || -> Result<String, String> {
            index += 1;
            args.get(index)
                .cloned()
                .ok_or_else(|| format!("{flag} requires a value"))
        };
        match flag {
            "--host" => host = Some(value()?),
            "--port" => {
                port = Some(
                    value()?
                        .parse::<u16>()
                        .map_err(|_| "--port must be an integer".to_string())?,
                );
            }
            "--api-token" => api_token = Some(value()?),
            "--state-dir" => state_dir = Some(std::path::PathBuf::from(value()?)),
            "--request-timeout" => {
                request_timeout = Some(
                    value()?
                        .parse::<f64>()
                        .map_err(|_| "--request-timeout must be a number".to_string())?,
                );
            }
            "--idle-timeout" => {
                idle_timeout = config::parse_seconds(Some(&value()?)).map_err(|e| e.0)?;
            }
            "--allow-unsafe-network" => allow_unsafe_network = true,
            other => return Err(format!("unknown daemon option {other}")),
        }
        index += 1;
    }

    let base = config::load_config_from_env().map_err(|e| e.0)?;
    let mut overrides: std::collections::HashMap<String, Option<serde_json::Value>> =
        std::collections::HashMap::new();
    if let Some(host) = host {
        overrides.insert("host".into(), Some(serde_json::json!(host)));
    }
    if let Some(port) = port {
        overrides.insert("port".into(), Some(serde_json::json!(port)));
    }
    if let Some(api_token) = api_token {
        overrides.insert("api_token".into(), Some(serde_json::json!(api_token)));
    }
    if let Some(state_dir) = state_dir {
        overrides.insert(
            "state_dir".into(),
            Some(serde_json::json!(state_dir.to_string_lossy())),
        );
    }
    if let Some(request_timeout) = request_timeout {
        overrides.insert(
            "request_timeout_seconds".into(),
            Some(serde_json::json!(request_timeout)),
        );
    }
    if let Some(idle_timeout) = idle_timeout {
        overrides.insert(
            "idle_timeout_seconds".into(),
            Some(serde_json::json!(idle_timeout)),
        );
    }
    if allow_unsafe_network {
        overrides.insert("allow_unsafe_network".into(), Some(serde_json::json!(true)));
    }
    let config = config::with_overrides(&base, &overrides).map_err(|e| e.0)?;

    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime.block_on(server::serve_forever(config))
}
