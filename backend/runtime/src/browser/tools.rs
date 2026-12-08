//! The agent's `browser` tool: one tool whose `operation` argument selects the action, so
//! each operation gets its own grant check and cancellation rule. Parsing and
//! classification are pure; only the effect touches the browser.
use super::{
    service::{
        agent_command, agent_discard_download, agent_list_downloads, agent_request_takeover,
        agent_save_download,
    },
    sessions::Outcome,
};
use crate::tools::presentation::{ok, unknown};
use crate::{
    resources::RuntimeHandles,
    runs::context::AdmittedRunRequest,
    storage::db::Database,
    tools::{presentation::failed, registry::tool},
};
use kanto_contracts::browser::{
    valid_download_id, valid_file_choice, valid_profile, BrowserAdblockLevel, BrowserAdblockScope,
    BrowserCommand, MAX_CHOSEN_FILES, MAX_KEY, MAX_PROFILE_NAME, MAX_REFERENCE, MAX_SCROLL,
    MAX_SELECTOR, MAX_TEXT, MAX_URL,
};
use kanto_contracts::browser::{BrowserDownload, BrowserError};
use kanto_contracts::providers::wire::{ToolCall, ToolDefinition};
use kanto_contracts::tools::ProjectToolResult;
use serde::{de, Deserialize, Deserializer};
use serde_json::{json, Value};
use std::path::Path;

const DESCRIPTION: &str = "Use the owner's managed browser on this runtime. The owner can watch it and take over. Operations: navigate (url), snapshot (page text with @e refs for links, buttons and fields), click or fill (selector: a ref from the latest snapshot such as @e12, or a CSS selector), type (text into the focused element), press (key such as Enter), scroll (dx, dy), screenshot (saved as an attachment of this run's project and chat), tabs (action list, new with optional url, select or close with tab), downloads (files the browser downloaded, with their download ids), save_download (download_id: keep a ready download as an attachment), discard_download (download_id: remove an unsaved download), choose_files (attachment_ids, and the chooser id shown while a page's file chooser is open), adblock (ad blocking, on at standard for every page: without level it reports the tab's level and what it blocked; level off, standard, aggressive or inherit changes it for the tab, or with scope site for every page of the tab's site; tab defaults to the active one). Observation needs at least a read-only grant for the profile; navigation, input, saving, discarding and choosing files need a full grant. Only http and https addresses open, including local and private network sites. Input is refused while the owner holds control. Use request_takeover (reason) to ask the owner to work in the current tab and hand it back.";

pub fn definition() -> ToolDefinition {
    tool("browser", DESCRIPTION, schema())
}

fn schema() -> Value {
    let shape = |operation: &str, required: &[&str], optional: &[&str], action: Option<&str>| {
        let mut properties = serde_json::Map::new();
        properties.insert("operation".into(), json!({"enum": [operation]}));
        properties.insert("profile".into(), json!({}));
        let mut keys = vec!["operation"];
        keys.extend_from_slice(required);
        for key in required.iter().chain(optional) {
            properties.insert((*key).into(), json!({}));
        }
        if let Some(action) = action {
            properties.insert("action".into(), json!({"enum": [action]}));
        }
        if operation == "type" {
            properties.insert("text".into(), json!({"minLength": 1}));
        }
        json!({
            "properties": properties,
            "required": keys,
            "additionalProperties": false,
        })
    };
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "operation": {
                "type": "string",
                "enum": ["navigate", "snapshot", "click", "fill", "type", "press", "scroll", "screenshot", "tabs", "downloads", "save_download", "discard_download", "choose_files", "adblock", "request_takeover"]
            },
            "reason": {"type": "string", "minLength": 1, "maxLength": 300},
            "url": {"type": "string", "minLength": 1, "maxLength": MAX_URL},
            "selector": {"type": "string", "minLength": 1, "maxLength": MAX_SELECTOR},
            "text": {"type": "string", "maxLength": MAX_TEXT},
            "key": {"type": "string", "maxLength": MAX_KEY, "pattern": "^[A-Za-z0-9+_-]+$"},
            "dx": {"type": "integer", "minimum": -MAX_SCROLL, "maximum": MAX_SCROLL},
            "dy": {"type": "integer", "minimum": -MAX_SCROLL, "maximum": MAX_SCROLL},
            "action": {"type": "string", "enum": ["list", "new", "select", "close"]},
            "tab": {"type": "integer", "minimum": 1, "maximum": u32::MAX},
            "level": {"type": "string", "enum": ["off", "standard", "aggressive", "inherit"], "description": "Ad blocking level; inherit drops the tab's or site's own level."},
            "scope": {"type": "string", "enum": ["tab", "site"], "description": "Set the level for this tab (default) or for every page of its site."},
            "download_id": {"type": "string", "pattern": "^dl_[0-9a-f]{32}$", "description": "A download id from the downloads list."},
            "attachment_ids": {
                "type": "array",
                "minItems": 1,
                "maxItems": MAX_CHOSEN_FILES,
                "items": {"type": "string", "minLength": 1, "maxLength": MAX_REFERENCE},
                "description": "Attachments from this run's project to give the open file chooser."
            },
            "chooser": {"type": "string", "minLength": 1, "maxLength": MAX_REFERENCE, "description": "The id of the open file chooser."},
            "profile": {
                "type": "string",
                "maxLength": MAX_PROFILE_NAME,
                "pattern": "^[a-z0-9][a-z0-9-]*$",
                "description": "Browser profile ID; if omitted, uses the saved agent profile or the sandbox."
            }
        },
        "required": ["operation"],
        "oneOf": [
            shape("navigate", &["url"], &[], None),
            shape("snapshot", &[], &[], None),
            shape("click", &["selector"], &[], None),
            shape("fill", &["selector", "text"], &[], None),
            shape("type", &["text"], &[], None),
            shape("press", &["key"], &[], None),
            shape("scroll", &[], &["dx", "dy"], None),
            shape("screenshot", &[], &[], None),
            shape("tabs", &[], &[], Some("list")),
            shape("tabs", &["action"], &["url"], Some("new")),
            shape("tabs", &["action", "tab"], &[], Some("select")),
            shape("tabs", &["action", "tab"], &[], Some("close")),
            shape("downloads", &[], &[], None),
            shape("save_download", &["download_id"], &[], None),
            shape("discard_download", &["download_id"], &[], None),
            shape("choose_files", &["attachment_ids", "chooser"], &[], None),
            shape("adblock", &[], &["tab", "level", "scope"], None),
            shape("request_takeover", &["reason"], &[], None),
        ]
    })
}

/// What one call asks for. Page commands go to the browser. Downloads and file choosers
/// are attachment operations, which the runtime resolves for the calling run.
#[derive(Debug, PartialEq)]
pub(crate) enum Operation {
    RequestTakeover(String),
    Command(BrowserCommand),
    Downloads,
    SaveDownload(String),
    DiscardDownload(String),
    ChooseFiles {
        attachment_ids: Vec<String>,
        chooser: String,
    },
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum Arguments {
    RequestTakeover {
        reason: String,
    },
    Navigate {
        url: String,
    },
    Snapshot {},
    Click {
        selector: String,
    },
    Fill {
        selector: String,
        text: String,
    },
    Type {
        text: String,
    },
    Press {
        key: String,
    },
    Scroll {
        #[serde(default, deserialize_with = "scroll_delta")]
        dx: i64,
        #[serde(default, deserialize_with = "scroll_delta")]
        dy: i64,
    },
    Screenshot {},
    Tabs {
        #[serde(default)]
        action: TabsAction,
        #[serde(default, deserialize_with = "tab_url")]
        url: Option<String>,
        #[serde(default, deserialize_with = "tab_id")]
        tab: Option<u32>,
    },
    Downloads {},
    SaveDownload {
        download_id: String,
    },
    DiscardDownload {
        download_id: String,
    },
    ChooseFiles {
        attachment_ids: Vec<String>,
        chooser: String,
    },
    Adblock {
        #[serde(default, deserialize_with = "tab_id")]
        tab: Option<u32>,
        #[serde(default)]
        level: Option<BrowserAdblockLevel>,
        #[serde(default)]
        scope: BrowserAdblockScope,
    },
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TabsAction {
    #[default]
    List,
    New,
    Select,
    Close,
}

// JSON Schema integers include numbers such as 300.0. All of these bounds are
// small enough to represent exactly as f64.
fn integer<'de, D: Deserializer<'de>>(input: D, min: i64, max: i64) -> Result<i64, D::Error> {
    serde_json::Number::deserialize(input)?
        .as_f64()
        .filter(|value| value.fract() == 0.0 && (min as f64..=max as f64).contains(value))
        .map(|value| value as i64)
        .ok_or_else(|| de::Error::custom("Expected an integer in range."))
}

fn scroll_delta<'de, D: Deserializer<'de>>(input: D) -> Result<i64, D::Error> {
    integer(input, -MAX_SCROLL, MAX_SCROLL)
}

fn tab_id<'de, D: Deserializer<'de>>(input: D) -> Result<Option<u32>, D::Error> {
    integer(input, 1, i64::from(u32::MAX)).map(|tab| Some(tab as u32))
}

fn tab_url<'de, D: Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    String::deserialize(input).map(Some)
}

/// The profile and operation one call names. Bounds are checked before any effect.
pub(crate) fn parse(arguments: &Value) -> Result<(Option<String>, Operation), String> {
    let mut fields = arguments
        .as_object()
        .cloned()
        .ok_or("Choose a browser operation.")?;
    let profile = fields
        .remove("profile")
        .map(|value| {
            value
                .as_str()
                .filter(|id| valid_profile(id))
                .map(str::to_owned)
                .ok_or("The browser profile name is not valid.")
        })
        .transpose()?;
    let fields: Arguments =
        serde_json::from_value(Value::Object(fields)).map_err(|error| error.to_string())?;
    let operation = match fields {
        Arguments::RequestTakeover { reason } => {
            let reason = reason.trim();
            if reason.is_empty()
                || reason.chars().count() > 300
                || reason.chars().any(char::is_control)
            {
                return Err("Give a short reason for taking over the browser.".into());
            }
            Operation::RequestTakeover(reason.into())
        }
        Arguments::Downloads {} => Operation::Downloads,
        Arguments::SaveDownload { download_id } if valid_download_id(&download_id) => {
            Operation::SaveDownload(download_id)
        }
        Arguments::DiscardDownload { download_id } if valid_download_id(&download_id) => {
            Operation::DiscardDownload(download_id)
        }
        Arguments::SaveDownload { .. } | Arguments::DiscardDownload { .. } => {
            return Err("Give the download_id from the downloads list.".into());
        }
        Arguments::ChooseFiles {
            attachment_ids,
            chooser,
        } => {
            if !valid_file_choice(&attachment_ids, &chooser) {
                return Err("The files or file chooser are not valid.".into());
            }
            Operation::ChooseFiles {
                attachment_ids,
                chooser,
            }
        }
        arguments => {
            let command = match arguments {
                Arguments::Navigate { url } => BrowserCommand::Navigate { url, target: None },
                Arguments::Snapshot {} => BrowserCommand::Snapshot,
                Arguments::Click { selector } => BrowserCommand::Click { selector },
                Arguments::Fill { selector, text } => BrowserCommand::Fill { selector, text },
                Arguments::Type { text } => BrowserCommand::Type { text },
                Arguments::Press { key } => BrowserCommand::Press { key },
                Arguments::Scroll { dx, dy } => BrowserCommand::Wheel { dx, dy },
                Arguments::Screenshot {} => BrowserCommand::Screenshot,
                Arguments::Tabs { action, url, tab } => match (action, url, tab) {
                    (TabsAction::List, None, None) => BrowserCommand::Tabs,
                    (TabsAction::New, url, None) => BrowserCommand::NewTab { url },
                    (TabsAction::Select, None, Some(tab)) => BrowserCommand::SelectTab { tab },
                    (TabsAction::Close, None, Some(tab)) => BrowserCommand::CloseTab { tab },
                    _ => return Err("The fields do not match the tabs action.".into()),
                },
                Arguments::Adblock { tab, level, scope } => {
                    BrowserCommand::Adblock { tab, level, scope }
                }
                _ => unreachable!("download and file chooser operations are handled above"),
            };
            command.validate().map_err(|error| error.to_string())?;
            Operation::Command(command)
        }
    };
    Ok((profile, operation))
}

/// The title and target a browser call shows in the transcript, in plain words:
/// "Open page https://…", "Fill field #email", "Save download dl_…".
pub fn presentation(arguments: &Value) -> (String, Option<String>) {
    let text = |key: &str| {
        arguments
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let (title, target) = match text("operation").as_deref().unwrap_or_default() {
        "navigate" => ("Open page", text("url")),
        "snapshot" => ("Read page", None),
        "click" => ("Click", text("selector")),
        "fill" => ("Fill field", text("selector")),
        "type" => ("Type text", None),
        "press" => ("Press key", text("key")),
        "scroll" => ("Scroll page", None),
        "screenshot" => ("Take screenshot", None),
        "tabs" => match text("action").as_deref().unwrap_or("list") {
            "new" => ("Open tab", text("url")),
            "select" => ("Switch tab", None),
            "close" => ("Close tab", None),
            _ => ("List tabs", None),
        },
        "downloads" => ("List downloads", None),
        "save_download" => ("Save download", text("download_id")),
        "discard_download" => ("Discard download", text("download_id")),
        "choose_files" => ("Upload files", None),
        "adblock" if arguments.get("level").is_some() => ("Set ad blocking", text("level")),
        "adblock" => ("Check ad blocking", None),
        "request_takeover" => ("Request browser takeover", None),
        _ => ("Browser", None),
    };
    (title.to_owned(), target)
}

/// True when the operation only reads, so a cancelled run may drop it. Anything that acts
/// on a page or on a saved file settles first, so its outcome is recorded.
pub(crate) fn is_observation(arguments: &Value) -> bool {
    parse(arguments).is_ok_and(|(_, operation)| match operation {
        Operation::Command(command) => {
            !command.is_input() && !matches!(command, BrowserCommand::Screenshot)
        }
        Operation::Downloads => true,
        Operation::RequestTakeover(_)
        | Operation::SaveDownload(_)
        | Operation::DiscardDownload(_)
        | Operation::ChooseFiles { .. } => false,
    })
}

/// Runs one accepted call for the owner of its run. The grant and the effect are checked by
/// the browser service, never by the model's arguments.
pub(crate) async fn execute(
    database: &Database,
    handles: &RuntimeHandles,
    data_dir: &Path,
    owner: &str,
    request: &AdmittedRunRequest,
    run_id: &str,
    call: &ToolCall,
) -> ProjectToolResult {
    if let Err(error) = require_browser_grant(database, owner, request.bot_id.as_deref()).await {
        return failed(error.to_string());
    }
    let (profile, operation) = match parse(&call.arguments) {
        Ok(parsed) => parsed,
        Err(message) => return failed(message),
    };
    perform(
        database,
        handles,
        data_dir,
        owner,
        request,
        run_id,
        profile.as_deref(),
        operation,
    )
    .await
}

async fn require_browser_grant(
    database: &Database,
    owner: &str,
    bot_id: Option<&str>,
) -> anyhow::Result<()> {
    if let Some(id) = bot_id {
        let bot = crate::storage::db::queries::bots::by_id(database, owner, id).await?;
        anyhow::ensure!(
            bot.is_some_and(|bot| bot.browser),
            "This bot may not use its browser."
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn perform(
    database: &Database,
    handles: &RuntimeHandles,
    data_dir: &Path,
    owner: &str,
    request: &AdmittedRunRequest,
    run_id: &str,
    profile: Option<&str>,
    operation: Operation,
) -> ProjectToolResult {
    let profile = match super::service::resolve_profile(database, owner, profile, true).await {
        Ok(id) => id,
        Err(error) => return browser_failed(error),
    };
    let profile = profile.as_str();
    match operation {
        Operation::RequestTakeover(reason) => match agent_request_takeover(
            database, handles, owner, run_id, request, profile, reason,
        )
        .await
        {
            Ok(()) => ok(
                "Asked the owner to take over this tab. They can hand it back from the browser.",
            ),
            Err(error) => browser_failed(error),
        },
        operation @ (Operation::Command(_) | Operation::ChooseFiles { .. }) => {
            let command = match operation {
                Operation::Command(command) => command,
                Operation::ChooseFiles {
                    attachment_ids,
                    chooser,
                } => {
                    let Some(project_directory_id) = request.project_directory_id.clone() else {
                        return failed("This run has no project for its attachments.");
                    };
                    BrowserCommand::ChooseFiles {
                        project_directory_id,
                        attachment_ids,
                        chooser,
                    }
                }
                _ => unreachable!("not a page command"),
            };
            match agent_command(
                database, handles, data_dir, owner, run_id, request, profile, command,
            )
            .await
            {
                Ok(outcome) => ok(render(outcome)),
                Err(error) => browser_failed(error),
            }
        }
        Operation::Downloads => match agent_list_downloads(database, owner, profile).await {
            Ok(downloads) => ok(render_downloads(&downloads)),
            Err(error) => browser_failed(error),
        },
        Operation::SaveDownload(id) => match agent_save_download(
            database, data_dir, handles, owner, run_id, request, profile, &id,
        )
        .await
        {
            Ok(attachment) => ok(format!(
                "Saved download {id} as attachment {} ({}).",
                attachment.file.id, attachment.file.name
            )),
            Err(error @ BrowserError::UnknownOutcome { .. }) => browser_failed(error),
            Err(error) => failed(error.message_with_details()),
        },
        Operation::DiscardDownload(id) => {
            match agent_discard_download(database, data_dir, owner, profile, &id).await {
                Ok(()) => ok(format!("Discarded download {id}.")),
                Err(error) => browser_failed(error),
            }
        }
    }
}

/// Classify an unknown outcome before its message is redacted.
fn browser_failed(error: BrowserError) -> ProjectToolResult {
    match error {
        BrowserError::UnknownOutcome { detail } => unknown(detail),
        // Why the browser could not start, in one plain sentence without paths.
        error @ BrowserError::Unavailable { .. } => failed(error.message_with_details()),
        error => failed(error.to_string()),
    }
}

/// The text the model reads back: any snapshot text, then the page address, the open tabs
/// with their ids for later `tabs` calls, and any file chooser waiting for files.
fn render(outcome: Outcome) -> String {
    let view = outcome.view;
    let mut lines: Vec<String> = Vec::new();
    if let Some(text) = outcome.text {
        lines.push(text);
    }
    lines.push(format!("URL: {}", view.url));
    lines.push(format!("Title: {}", view.title));
    for tab in &view.tabs {
        let marker = if tab.active { " (active)" } else { "" };
        lines.push(format!("tab {}{marker}: {} {}", tab.id, tab.url, tab.title));
    }
    if let Some(chooser) = &view.file_chooser {
        let mode = if chooser.multiple {
            "several files"
        } else {
            "one file"
        };
        lines.push(format!(
            "File chooser {} is open on tab {} for {mode}. Answer it with choose_files.",
            chooser.id, chooser.tab
        ));
    }
    lines.join("\n")
}

/// One line per download: its id, name, state and what is known about it.
fn render_downloads(downloads: &[BrowserDownload]) -> String {
    if downloads.is_empty() {
        return "No browser downloads.".into();
    }
    downloads
        .iter()
        .map(|download| {
            let mut line = format!(
                "download {} {} {}",
                download.id,
                download.name,
                download.state.as_str()
            );
            if let Some(size) = download.size {
                line.push_str(&format!(" {size} bytes"));
            }
            if let Some(id) = &download.attachment_id {
                line.push_str(&format!(" attachment {id}"));
            }
            if let Some(detail) = &download.detail {
                line.push_str(&format!(" ({detail})"));
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOWNLOAD: &str = "dl_0123456789abcdef0123456789abcdef";

    #[test]
    fn calls_show_plain_titles_and_targets() {
        let shown = |arguments: Value| presentation(&arguments);
        assert_eq!(
            shown(json!({"operation": "navigate", "url": "http://localhost/a"})),
            ("Open page".into(), Some("http://localhost/a".into()))
        );
        assert_eq!(
            shown(json!({"operation": "snapshot"})),
            ("Read page".into(), None)
        );
        assert_eq!(
            shown(json!({"operation": "fill", "selector": "#email", "text": "secret"})),
            ("Fill field".into(), Some("#email".into()))
        );
        assert_eq!(
            shown(json!({"operation": "save_download", "download_id": DOWNLOAD})),
            ("Save download".into(), Some(DOWNLOAD.into()))
        );
        assert_eq!(
            shown(json!({"operation": "tabs", "action": "close", "tab": 2})),
            ("Close tab".into(), None)
        );
        assert_eq!(
            shown(json!({"operation": "adblock", "level": "aggressive"})),
            ("Set ad blocking".into(), Some("aggressive".into()))
        );
        assert_eq!(shown(json!({})), ("Browser".into(), None));
    }

    #[test]
    fn operations_parse_to_the_commands_they_name() {
        let (profile, operation) = parse(&json!({"operation": "snapshot"})).unwrap();
        assert_eq!(profile, None);
        assert_eq!(operation, Operation::Command(BrowserCommand::Snapshot));
        let (_, operation) =
            parse(&json!({"operation": "tabs", "action": "select", "tab": 2})).unwrap();
        assert_eq!(
            operation,
            Operation::Command(BrowserCommand::SelectTab { tab: 2 })
        );
        let schema = jsonschema::validator_for(&schema()).unwrap();
        for (args, command) in [
            (
                json!({"operation": "scroll", "dy": 300}),
                BrowserCommand::Wheel { dx: 0, dy: 300 },
            ),
            (
                json!({"operation": "scroll", "dx": 0.0, "dy": 300}),
                BrowserCommand::Wheel { dx: 0, dy: 300 },
            ),
            (json!({"operation": "tabs"}), BrowserCommand::Tabs),
            (
                json!({"operation": "adblock", "tab": 2}),
                BrowserCommand::Adblock {
                    tab: Some(2),
                    level: None,
                    scope: BrowserAdblockScope::Tab,
                },
            ),
            (
                json!({"operation": "adblock", "level": "off", "scope": "site"}),
                BrowserCommand::Adblock {
                    tab: None,
                    level: Some(BrowserAdblockLevel::Off),
                    scope: BrowserAdblockScope::Site,
                },
            ),
            (
                json!({"operation": "tabs", "action": "new"}),
                BrowserCommand::NewTab { url: None },
            ),
        ] {
            assert!(schema.is_valid(&args), "{args}");
            assert_eq!(parse(&args).unwrap().1, Operation::Command(command));
        }
    }

    #[test]
    fn missing_or_invalid_arguments_are_refused_before_any_effect() {
        assert!(parse(&json!({"operation": "navigate"})).is_err());
        assert!(parse(&json!({"operation": "fill", "selector": "text=Save"})).is_err());
        assert!(parse(&json!({"operation": "tabs", "action": "select", "tab": 0})).is_err());
        assert!(parse(&json!({"operation": "launch"})).is_err());
        assert!(parse(&json!({"operation": "snapshot", "profile": "../host"})).is_err());
        assert!(parse(&json!({"operation": "press", "key": "a;b"})).is_err());
        assert!(parse(&json!({"operation": "scroll", "dyy": 300})).is_err());
        assert!(parse(&json!({"operation": "snapshot", "url": "https://example.com/"})).is_err());
        assert!(parse(&json!({"operation": "adblock", "scope": "site"})).is_err());
        let schema = jsonschema::validator_for(&schema()).unwrap();
        for args in [
            json!({"operation": "tabs", "action": "list", "tab": 1}),
            json!({"operation": "tabs", "tab": 2}),
            json!({"operation": "tabs", "action": "new", "url": null}),
            json!({"operation": "tabs", "action": "select"}),
            json!({"operation": "downloads", "download_id": DOWNLOAD}),
            json!({"operation": "scroll", "dx": 0.5, "dy": 300}),
            json!({"operation": "scroll", "dx": 10001.0}),
            json!({"operation": "adblock", "level": "max"}),
            json!({"operation": "adblock", "tab": 0}),
        ] {
            assert!(!schema.is_valid(&args), "{args}");
            assert!(parse(&args).is_err(), "{args}");
        }
    }

    #[test]
    fn only_reads_are_observation_so_cancellation_can_drop_them() {
        assert!(is_observation(&json!({"operation": "snapshot"})));
        assert!(is_observation(
            &json!({"operation": "tabs", "action": "list"})
        ));
        assert!(is_observation(&json!({"operation": "downloads"})));
        assert!(is_observation(&json!({"operation": "adblock"})));
        assert!(!is_observation(
            &json!({"operation": "adblock", "level": "off"})
        ));
        assert!(!is_observation(&json!({"operation": "screenshot"})));
        assert!(!is_observation(
            &json!({"operation": "tabs", "action": "select", "tab": 2})
        ));
        assert!(!is_observation(
            &json!({"operation": "click", "selector": "text=Go"})
        ));
        assert!(!is_observation(
            &json!({"operation": "tabs", "action": "new"})
        ));
        assert!(!is_observation(&json!({"operation": "unknown"})));
        assert!(!is_observation(
            &json!({"operation": "save_download", "download_id": DOWNLOAD})
        ));
        assert!(!is_observation(
            &json!({"operation": "choose_files", "attachment_ids": ["att_1"], "chooser": "c"})
        ));
    }

    #[test]
    fn download_and_chooser_operations_take_only_their_identifiers() {
        assert_eq!(
            parse(&json!({"operation": "save_download", "download_id": DOWNLOAD}))
                .unwrap()
                .1,
            Operation::SaveDownload(DOWNLOAD.into())
        );
        assert!(parse(&json!({"operation": "save_download", "download_id": "../etc"})).is_err());
        assert!(parse(&json!({"operation": "discard_download"})).is_err());
        assert_eq!(
            parse(
                &json!({"operation": "choose_files", "attachment_ids": ["att_1"], "chooser": "c1"})
            )
            .unwrap()
            .1,
            Operation::ChooseFiles {
                attachment_ids: vec!["att_1".into()],
                chooser: "c1".into(),
            }
        );
        assert!(parse(
            &json!({"operation": "choose_files", "attachment_ids": [], "chooser": "c1"})
        )
        .is_err());
        let too_many: Vec<String> = (0..=MAX_CHOSEN_FILES).map(|n| format!("att_{n}")).collect();
        assert!(parse(
            &json!({"operation": "choose_files", "attachment_ids": too_many, "chooser": "c1"})
        )
        .is_err());
        assert!(parse(&json!({"operation": "choose_files", "attachment_ids": ["att_1"]})).is_err());
    }
}

#[cfg(test)]
mod grant_tests {
    use super::*;

    #[tokio::test]
    async fn browser_grant_is_checked_for_the_current_owned_bot() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::migrations::canonical::migrate(&database)
            .await
            .unwrap();
        let owner = crate::identity::Principal::verified("owner".into(), "admin".into());
        let mut draft = kanto_contracts::bots::NewBot {
            name: "Research".into(),
            agent_id: "lead".into(),
            ..Default::default()
        };
        let bot = crate::bots::create(&database, &owner, &draft)
            .await
            .unwrap();
        assert!(require_browser_grant(&database, "owner", None)
            .await
            .is_ok());
        assert!(require_browser_grant(&database, "owner", Some(&bot.id))
            .await
            .is_err());
        draft.browser = true;
        let edit = kanto_contracts::bots::UpdateBot {
            id: bot.id.clone(),
            expected_revision: bot.revision,
            draft,
        };
        crate::bots::update(&database, &owner, &edit).await.unwrap();
        assert!(require_browser_grant(&database, "owner", Some(&bot.id))
            .await
            .is_ok());
        assert!(require_browser_grant(&database, "other", Some(&bot.id))
            .await
            .is_err());
    }
}
