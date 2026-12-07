//! Durable bots. A bot is a persistent teammate: its own identity, its own
//! standing instructions and its own threads. An optional agent contributes its
//! prompt stack; the bot has its own model selection.
use crate::memory::MemoryLayers;
use crate::providers::pools::ModelSelection;
use serde::{Deserialize, Serialize};

/// What a bot must ask about before acting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BotScope {
    Project(String),
    AllProjects,
    Commands,
    Secret(String),
    /// One use of a specific saved secret revision by this tool call.
    SecretUse(String),
    Messages,
}

impl BotScope {
    pub fn key(&self) -> String {
        match self {
            Self::Project(id) => format!("project:{id}"),
            Self::AllProjects => "project:*".into(),
            Self::Commands => "commands".into(),
            Self::Secret(name) => format!("secret:{name}"),
            Self::SecretUse(reference) => format!("secret_use:{reference}"),
            Self::Messages => "messages".into(),
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "project:*" => Some(Self::AllProjects),
            "commands" => Some(Self::Commands),
            "messages" => Some(Self::Messages),
            _ => match key.split_once(':') {
                Some(("project", id)) if !id.is_empty() => Some(Self::Project(id.into())),
                Some(("secret", name)) if !name.is_empty() => Some(Self::Secret(name.into())),
                Some(("secret_use", reference)) if !reference.is_empty() => {
                    Some(Self::SecretUse(reference.into()))
                }
                _ => None,
            },
        }
    }
}

impl Serialize for BotScope {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.key())
    }
}

impl<'de> Deserialize<'de> for BotScope {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let key = String::deserialize(deserializer)?;
        Self::from_key(&key).ok_or_else(|| serde::de::Error::custom("unknown bot scope"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotAsk {
    pub id: String,
    pub run_id: String,
    pub bot_id: String,
    pub chat_id: i64,
    pub call_id: Option<String>,
    pub scope: BotScope,
    pub action: String,
    pub command: Option<String>,
    /// Whether the redacted command was cut short; unknown in old records.
    #[serde(default)]
    pub command_truncated: Option<bool>,
    pub created_at: i64,
    pub answer: Option<BotAskAnswer>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotAskAnswer {
    Allowed,
    DeniedByYou,
    Stopped,
}

impl BotAsk {
    pub const fn lead(&self) -> &'static str {
        match self.answer {
            Some(answer) => answer.lead(),
            None => "Waiting for your OK",
        }
    }
}

impl BotAskAnswer {
    pub const fn lead(self) -> &'static str {
        match self {
            Self::Allowed => "You allowed",
            Self::DeniedByYou => "You denied",
            Self::Stopped => "Not answered, the run stopped",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ToolWaiting {
    BotAsk { ask_id: String },
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct AnswerBotAsk {
    pub allow: bool,
}

/// Where a bot's commands and file tools run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum EngineConfig {
    /// This computer, as the signed-in user.
    Host,
    /// This computer inside a sandbox.
    Sandbox {
        #[serde(default)]
        network: bool,
    },
    /// A rootless container using Kanto's image.
    Container { network: bool, desktop: bool },
    /// A virtual machine using Kanto's image and resource sizes.
    VirtualMachine {},
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self::Sandbox { network: false }
    }
}

impl EngineConfig {
    /// A new container has network access and an on-demand desktop.
    pub const fn container() -> Self {
        Self::Container {
            network: true,
            desktop: true,
        }
    }

    /// The stable key for this engine. It matches the `kind` tag in stored JSON.
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Sandbox { .. } => "sandbox",
            Self::Container { .. } => "container",
            Self::VirtualMachine {} => "virtual_machine",
        }
    }
    /// Plain name for the editor, the bot list and status lines.
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Host => "This computer",
            Self::Sandbox { .. } => "Sandbox (bwrap)",
            Self::Container { .. } => "Container",
            Self::VirtualMachine {} => "Virtual machine",
        }
    }
    /// The one line a bot's prompt gets about where its commands run.
    pub const fn prompt_line(&self) -> Option<&'static str> {
        match self {
            Self::Host => Some("Your commands run on this computer."),
            Self::Sandbox { .. } => None,
            Self::Container { .. } => Some("Your commands run in a container on this computer."),
            Self::VirtualMachine {} => Some("Your commands run in a virtual machine."),
        }
    }
}

/// One project the bot can use in its own system.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectGrant {
    pub project_id: String,
}

impl ProjectGrant {
    pub fn new(project_id: String) -> Self {
        Self { project_id }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BotProjects {
    #[serde(rename = "projects")]
    pub rows: Vec<ProjectGrant>,
    pub any_project: bool,
}

impl BotProjects {
    pub fn chosen(rows: Vec<ProjectGrant>) -> Self {
        Self {
            rows,
            ..Self::default()
        }
    }

    pub fn reaches(&self, project_id: &str) -> bool {
        self.any_project || self.rows.iter().any(|row| row.project_id == project_id)
    }
}

/// Keep non-project asks for currently granted scopes, at most once each.
pub fn kept_asks(asks: &[BotScope]) -> Vec<BotScope> {
    let mut kept = Vec::new();
    for scope in asks {
        let reachable = match scope {
            BotScope::Project(_)
            | BotScope::AllProjects
            | BotScope::SecretUse(_)
            | BotScope::Secret(_) => false,
            BotScope::Commands | BotScope::Messages => true,
        };
        if reachable && !kept.contains(scope) {
            kept.push(scope.clone());
        }
    }
    kept
}

/// Schedules and channels removed with the bot, and any bot-owned secrets (not shared grants).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotBelongings {
    pub schedules: u64,
    pub channels: u64,
    pub secrets: u64,
    #[serde(default)]
    pub projects: u64,
}

/// Delete saved project registrations, never directories or transcripts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotProjectDeletion {
    #[default]
    KeepProjects,
    DeleteProjects,
}

pub const BOT_STARTED_CHAT_PAGE_SIZE: usize = 30;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotStartedChat {
    pub chat_id: i64,
    pub title: String,
    pub project_id: Option<i64>,
    pub updated_at: String,
    /// Unix seconds when the chat's current run started; absent when nothing runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_since: Option<i64>,
    /// A run is admitted but none has started yet ("Queued").
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub queued: bool,
}

pub const BOT_EVENT_PAGE_SIZE: usize = 30;

/// What a bot did, for its Recent list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotEventKind {
    RunStarted,
    RunFinished,
    RunFailed,
    /// One of its schedules started a run.
    ScheduleFired,
    /// It wrote in a chat; one event per chat, at its newest message there.
    Wrote,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotEvent {
    /// Stable across pages, unique in the feed.
    pub id: String,
    pub kind: BotEventKind,
    /// Unix seconds.
    pub at: i64,
    /// The chat it happened in.
    pub chat_id: i64,
    pub chat_title: String,
    pub project_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// The schedule's name, for `ScheduleFired`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<String>,
    /// Why it failed, for `RunFailed`: one short line, secret values masked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The last event of a page; send it as `before` to read older ones.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotEventCursor {
    pub at: i64,
    pub id: String,
}

/// Newest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotEvents {
    pub events: Vec<BotEvent>,
    pub next: Option<BotEventCursor>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotStartedChats {
    pub chats: Vec<BotStartedChat>,
    /// Exclusive chat-ID cursor; send as `before` to read the next page.
    pub next_before: Option<i64>,
}

/// A position in the roster, ordered newest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotCursor {
    pub created_at: i64,
    pub id: String,
}

/// When the owner last wrote in one of a bot's chats, for ordering bot rows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotActivity {
    pub bot_id: String,
    /// Unix seconds of the newest message the owner typed in a chat with this bot.
    pub last_user_message_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotPage {
    pub bots: Vec<Bot>,
    pub next: Option<BotCursor>,
}

/// Worktree changes not yet in the project, or differences between a plain
/// copy and its current project directory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotChange {
    pub bot_id: String,
    pub project_id: String,
    /// The bot's copy folder.
    pub path: String,
    /// The bot's branch, for a worktree copy.
    pub branch: Option<String>,
    /// Why the copy could not be checked, rather than a count of zero changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scan_fault: Option<String>,
    pub files: u32,
    pub added: u32,
    pub removed: u32,
    /// The first six changed files.
    pub paths: Vec<String>,
    /// No counts or paths could be determined for this copy.
    pub comparison_unavailable: bool,
    /// The bot's newest chat in this project.
    pub chat_id: Option<i64>,
    /// Unix seconds of the newest change.
    pub updated_at: i64,
}

/// Which bot copy to discard or merge.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotChangeTarget {
    pub bot_id: String,
    pub project_id: String,
}

/// Bounded inventory for Review. The revision guards subsequent reads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotChangeReview {
    pub revision: String,
    pub files: u32,
    pub paths: Vec<String>,
    pub truncated: bool,
}

/// Read one named file from the reviewed copy, not an arbitrary host path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotChangeFileRequest {
    pub target: BotChangeTarget,
    pub revision: String,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "text", rename_all = "snake_case")]
pub enum BotChangeFileSide {
    Missing,
    Unavailable,
    Text(String),
}

/// The baseline and working text. Missing is different from an empty file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotChangeFile {
    pub path: String,
    pub before: BotChangeFileSide,
    pub after: BotChangeFileSide,
}

/// What happened after a merge was attempted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BotMerge {
    Merged { message: String },
    CleanupFailed,
}

impl BotMerge {
    pub fn into_message(self) -> String {
        match self {
            Self::Merged { message } => message,
            Self::CleanupFailed => {
                "Couldn't undo the merge. Check the project before trying again.".into()
            }
        }
    }
}

/// Permission to use one of this machine's saved secrets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretGrant {
    pub id: String,
}

/// A bot's effective, public run context. Secret values never appear here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotContext {
    pub id: String,
    pub name: String,
    pub browser: bool,
    pub ask_risky: bool,
    pub secrets: Vec<String>,
    pub projects: Vec<BotContextProject>,
    pub channels: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotContextProject {
    pub id: String,
    pub name: String,
    pub made: bool,
}

/// A durable teammate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bot {
    pub id: String,
    pub name: String,
    /// Bounded raster avatar data URL, or empty for the generated face.
    pub icon: String,
    /// Draws the generated face when `icon` is not a picture; New look rolls a fresh one.
    #[serde(default)]
    pub avatar_seed: String,
    /// Standing instructions for the bot's own stack, used when no agent is selected.
    pub instructions: String,
    /// Agent whose prompt stack the bot uses, or an empty string for the bot’s own.
    #[serde(default)]
    pub agent_id: String,
    /// An exact selection. Unpinned bots fall back to the machine's default runtime.
    #[serde(default)]
    pub model_selection: Option<ModelSelection>,
    pub provider: String,
    pub model: String,
    pub thinking_variant: String,
    /// Where this bot's commands and file tools run.
    #[serde(default)]
    pub engine: EngineConfig,
    #[serde(default)]
    pub ask_first: Vec<BotScope>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub browser: bool,
    /// Explicit grants to secrets of this machine. Values never appear here.
    #[serde(default)]
    pub secrets: Vec<SecretGrant>,
    #[serde(flatten)]
    pub projects: BotProjects,
    /// The independent memory layers used in this bot’s chats.
    #[serde(default = "MemoryLayers::bot_default")]
    pub memory: MemoryLayers,
    /// Increases on every saved edit; never derived from a timestamp.
    /// Legacy run snapshots without a revision cannot be used for an update.
    #[serde(default)]
    pub revision: i64,
    pub created_at: i64,
}

impl Bot {
    /// The bot’s identity and engine, independent of its selected prompt stack.
    pub fn identity_prompt(&self) -> String {
        let mut prompt = format!(
            "You are {}, a durable teammate the user keeps.",
            self.name.trim()
        );
        if let Some(line) = self.engine.prompt_line() {
            prompt.push_str("\n\n");
            prompt.push_str(line);
        }
        prompt
    }
}

/// A bot editor’s settings, with an optional identity reserved by the create page.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewBot {
    /// Optional client-picked ID for a new bot with draft-owned secrets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub icon: String,
    /// Draws the generated face when `icon` is not a picture; New look rolls a fresh one.
    #[serde(default)]
    pub avatar_seed: String,
    #[serde(default)]
    pub instructions: String,
    #[serde(default)]
    pub agent_id: String,
    #[serde(default)]
    pub model_selection: Option<ModelSelection>,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub thinking_variant: String,
    #[serde(default)]
    pub engine: EngineConfig,
    #[serde(default)]
    pub ask_first: Vec<BotScope>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub browser: bool,
    /// Saved secret names the bot may use, by name. Values are never sent here.
    #[serde(default)]
    pub secrets: Vec<SecretGrant>,
    #[serde(flatten)]
    pub projects: BotProjects,
    /// Omitted settings use both bot memory layers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<MemoryLayers>,
}

/// Replace a bot's editable fields only if they still match the opened version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateBot {
    pub id: String,
    pub expected_revision: i64,
    pub draft: NewBot,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bot_scopes_round_trip_through_their_keys() {
        let scopes = vec![
            BotScope::Project("lab".into()),
            BotScope::AllProjects,
            BotScope::Commands,
            BotScope::Secret("GITHUB_TOKEN".into()),
            BotScope::Messages,
        ];
        let keys = serde_json::json!([
            "project:lab",
            "project:*",
            "commands",
            "secret:GITHUB_TOKEN",
            "messages"
        ]);
        assert_eq!(serde_json::to_value(&scopes).unwrap(), keys);
        assert_eq!(
            serde_json::from_value::<Vec<BotScope>>(keys).unwrap(),
            scopes
        );
    }

    #[test]
    fn only_command_and_message_asks_survive() {
        let kept = kept_asks(&[
            BotScope::Commands,
            BotScope::Commands,
            BotScope::AllProjects,
            BotScope::Project("lab".into()),
            BotScope::Secret("KEY".into()),
            BotScope::Secret("MISSING".into()),
        ]);
        assert_eq!(kept, vec![BotScope::Commands]);
    }

    #[test]
    fn bot_updates_require_a_revision_but_creation_does_not() {
        let draft = serde_json::json!({"name":"Teammate", "agent_id":"agent"});
        assert!(serde_json::from_value::<NewBot>(draft.clone()).is_ok());
        assert!(serde_json::from_value::<UpdateBot>(serde_json::json!({
            "id":"bot", "draft":draft
        }))
        .is_err());
        let update: UpdateBot = serde_json::from_value(serde_json::json!({
            "id":"bot", "expected_revision":7, "draft":draft
        }))
        .unwrap();
        assert_eq!(update.expected_revision, 7);
        assert!(update.draft.ask_first.is_empty());
        assert!(serde_json::from_value::<UpdateBot>(serde_json::json!({
            "id":"bot", "expected_revision":7, "draft":draft, "principal_id":"other"
        }))
        .is_err());
    }

    #[test]
    fn the_face_seed_defaults_to_empty_and_travels_with_the_draft() {
        let draft = serde_json::json!({"name":"Teammate", "agent_id":"agent"});
        assert_eq!(
            serde_json::from_value::<NewBot>(draft).unwrap().avatar_seed,
            ""
        );
        let draft =
            serde_json::json!({"name":"Teammate", "agent_id":"agent", "avatar_seed":"juno"});
        let new: NewBot = serde_json::from_value(draft).unwrap();
        assert_eq!(serde_json::to_value(&new).unwrap()["avatar_seed"], "juno");
    }

    #[test]
    fn a_bot_identity_does_not_add_a_second_prompt_stack() {
        let bot = Bot {
            id: "bot_1".into(),
            name: "Researcher".into(),
            icon: "🔭".into(),
            avatar_seed: "scout".into(),
            instructions: "Cite primary sources.".into(),
            agent_id: "coding".into(),
            model_selection: None,
            provider: "p".into(),
            model: "m".into(),
            thinking_variant: String::new(),
            engine: EngineConfig::Host,
            ask_first: vec![],
            tag: None,
            browser: false,
            secrets: Vec::new(),

            projects: BotProjects::default(),
            memory: MemoryLayers::BOTH,
            revision: 1,
            created_at: 0,
        };
        assert!(bot.identity_prompt().contains("You are Researcher"));
        assert!(!bot.identity_prompt().contains("Cite primary sources."));
        assert!(bot
            .identity_prompt()
            .contains("Your commands run on this computer."));
    }

    #[test]
    fn engine_settings_round_trip_only_the_mock_fields() {
        let new: NewBot =
            serde_json::from_value(serde_json::json!({"name":"Teammate","agent_id":"agent"}))
                .unwrap();
        assert_eq!(new.engine, EngineConfig::Sandbox { network: false });
        let cases = [
            (EngineConfig::Host, serde_json::json!({"kind":"host"})),
            (
                EngineConfig::default(),
                serde_json::json!({"kind":"sandbox","network":false}),
            ),
            (
                EngineConfig::container(),
                serde_json::json!({"kind":"container","network":true,"desktop":true}),
            ),
            (
                EngineConfig::Container {
                    network: false,
                    desktop: false,
                },
                serde_json::json!({"kind":"container","network":false,"desktop":false}),
            ),
            (
                EngineConfig::VirtualMachine {},
                serde_json::json!({"kind":"virtual_machine"}),
            ),
        ];
        for (engine, json) in cases {
            assert_eq!(serde_json::to_value(&engine).unwrap(), json);
            assert_eq!(
                serde_json::from_value::<EngineConfig>(json.clone()).unwrap(),
                engine
            );
            assert_eq!(json["kind"], engine.kind());
            assert!(!engine.label().is_empty());
        }
        for removed in [
            serde_json::json!({"kind":"remote","port":22}),
            serde_json::json!({"kind":"container","network":false,"desktop":true,"image":"alpine"}),
            serde_json::json!({"kind":"virtual_machine","image":"debian","cpus":2,"memory_mb":2048}),
        ] {
            assert!(serde_json::from_value::<EngineConfig>(removed).is_err());
        }
    }

    #[test]
    fn sandbox_has_no_caption() {
        assert_eq!(EngineConfig::Sandbox { network: false }.prompt_line(), None);
        assert_eq!(EngineConfig::Sandbox { network: true }.prompt_line(), None);
        assert_eq!(
            EngineConfig::Sandbox { network: false }.label(),
            "Sandbox (bwrap)"
        );
    }

    #[test]
    fn copy_only_grants_and_bot_context_match_the_wire() {
        let draft: NewBot = serde_json::from_value(serde_json::json!({
            "name":"Bot","projects":[{"projectId":"lab"}],"anyProject":false,
            "secrets":[{"id":"machine-secret"}]
        }))
        .unwrap();
        assert!(draft.projects.reaches("lab"));
        assert!(!draft.projects.reaches("other"));
        let encoded = serde_json::to_value(&draft).unwrap();
        assert_eq!(
            encoded["projects"],
            serde_json::json!([{"projectId":"lab"}])
        );
        assert_eq!(encoded["anyProject"], false);
        assert_eq!(
            encoded["secrets"],
            serde_json::json!([{"id":"machine-secret"}])
        );
        assert!(encoded.get("spaces").is_none());
        assert!(serde_json::from_value::<ProjectGrant>(
            serde_json::json!({"projectId":"lab", "mode":"live"})
        )
        .is_err());
        assert!(serde_json::from_value::<SecretGrant>(serde_json::json!("NAME")).is_err());

        let wire = serde_json::json!({
            "id":"bot","name":"Bot","browser":false,"askRisky":true,
            "secrets":["DEPLOY_KEY"],"projects":[{"id":"lab","name":"Lab","made":false}],
            "channels":["Telegram"]
        });
        let context: BotContext = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&context).unwrap(), wire);
    }
}
