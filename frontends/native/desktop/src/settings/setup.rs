//! Setup, the mock's first-run flow (mock src/lib/setup): the whole window, the Kanto mark and
//! Skip setup on top, the progress under them, one decision per screen in a 680px column, Back
//! and the primary button at the bottom. It shows on this machine's first launch and whenever no
//! account is signed in, and Settings › Run setup again opens it. Start chatting saves what was
//! picked; Skip setup changes nothing. Either way setup is marked seen and a new chat opens.

use super::machines::{machine_meta, platform_label};
use super::model_rule::model_name;
use super::models::{read_catalogs, Catalogs};
use super::pools::defaults::{reasoning, shown_effort};
use super::prefs;
use super::providers::{provider_name, ProvidersPage};
use crate::live::{machine_label, Live};
use crate::session::Session;
use crate::theme::{px, Theme};
use crate::{icons, motion, net};
use gpui::{
    div, point, prelude::*, svg, Animation, AnimationExt, AnyElement, BoxShadow, ClickEvent,
    Context, Div, ElementId, Entity, EventEmitter, ExternalPaths, FocusHandle, FontWeight,
    KeyDownEvent, PathPromptOptions, Render, SharedString, Stateful, Subscription, Task, Window,
};
use kanto_client::configuration::ConfigurationConnection;
use kanto_client::connection::ClientError;
use kanto_client::conversations::ConversationConnection;
use kanto_client::machines::MachinesConnection;
use kanto_client::native::NativeConnection;
use kanto_client::providers::ProviderAccountsConnection;
use kanto_client::secrets::SecretsConnection;
use kanto_client::setup::SetupConnection;
use kanto_contracts::configuration::{default_main_agent_id, Configuration};
use kanto_contracts::conversations::sessions::{DefaultRuntimeSelection, StoredProject};
use kanto_contracts::machines::{PairedDevice, SetupPairingCode};
use kanto_contracts::providers::accounts::ProviderAccountView;
use kanto_contracts::providers::catalog::{ModelLifecycleStatus, ModelProtocol};
use kanto_contracts::providers::inventory::{all_providers, find_provider};
use kanto_contracts::providers::metadata::AuthType;
use kanto_contracts::providers::pools::ModelSelection;
use kanto_contracts::providers::ThinkingVariant;
use kanto_contracts::runs::access::AccessScope;
use kanto_contracts::secrets::{SshKeyCandidate, SshKeySelection};
use kanto_frontend_shared::presentation::relative_time::relative_time_ago;
use std::path::PathBuf;
use std::time::Duration;

/// The column every step sits in, and how far a step slides in from the side it comes from.
const COLUMN: f32 = 680.;
const STEP_SLIDE: f32 = 28.;
/// The model cards shown before "Show all".
const FEW_MODELS: usize = 6;
const FINISH_ERROR: &str = "Couldn't save all of setup.";
const SEEN_ERROR: &str = "Couldn't save the settings.";
const PAIR_ERROR: &str = "Couldn't make a pairing code.";
/// How often the paired devices are read again while the pairing code shows.
const DEVICE_POLL: Duration = Duration::from_secs(4);

pub enum SetupEvent {
    /// Finished or skipped: setup closes and a new chat opens.
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Welcome,
    Account,
    Machine,
    Projects,
    Keys,
    Model,
    Access,
    Ready,
}

/// The steps the progress counts, in order. Welcome comes before them.
const STEPS: [Step; 7] = [
    Step::Account,
    Step::Machine,
    Step::Projects,
    Step::Keys,
    Step::Model,
    Step::Access,
    Step::Ready,
];

impl Step {
    fn title(self) -> &'static str {
        match self {
            Self::Welcome => "Welcome to Kanto",
            Self::Account => "Connect a model account",
            Self::Machine => "Your machines",
            Self::Projects => "Pick your projects",
            Self::Keys => "Your SSH keys",
            Self::Model => "Choose a model",
            Self::Access => "How much can agents do?",
            Self::Ready => "Review your setup",
        }
    }

    fn line(self) -> &'static str {
        match self {
            Self::Welcome => "Agents for research, errands, bots and code, on your own machines.",
            Self::Account => "Your agents run on it. You can add more later.",
            Self::Machine => "Agents work on computers you own.",
            Self::Projects => "Folders agents can work in. You can skip this.",
            Self::Keys => "Found on this machine. Agents use them by name and never see them.",
            Self::Model => "New chats start with it. You can switch in any chat.",
            Self::Access => "What agents can touch. You can change it per chat.",
            Self::Ready => "Change anything now, or later in Settings.",
        }
    }

    fn index(self) -> Option<usize> {
        STEPS.iter().position(|step| *step == self)
    }
}

/// The primary button's words: Start chatting at the end, Skip for now on a step with nothing
/// picked that can be skipped, Continue otherwise.
fn primary_label(step: Step, folders: usize, projects: usize, keys: usize) -> &'static str {
    match step {
        Step::Ready => "Start chatting",
        Step::Projects if folders == 0 && projects == 0 => "Skip for now",
        Step::Keys if keys == 0 => "Skip for now",
        _ => "Continue",
    }
}

/// One provider tile, named as on Settings › Providers. A subscription signs in in the browser;
/// the rest take a key. Each opens the Providers flow at its method.
struct Tile {
    title: &'static str,
    line: &'static str,
    provider: &'static str,
    /// The connection method, or None for a provider with one.
    method: Option<&'static str>,
}

const TILES: [Tile; 6] = [
    Tile {
        title: "Claude Subscription",
        line: "Use your Claude plan",
        provider: "claude",
        method: Some("claude_code"),
    },
    Tile {
        title: "OpenAI Codex",
        line: "Use your ChatGPT plan",
        provider: "openai",
        method: Some("codex_signin"),
    },
    Tile {
        title: "GitHub Copilot",
        line: "Use your Copilot plan",
        provider: "github_copilot",
        method: Some("signin"),
    },
    Tile {
        title: "Gemini CLI Subscription",
        line: "Use your Google account",
        provider: "google",
        method: Some("gemini_signin"),
    },
    Tile {
        title: "OpenRouter",
        line: "Paste an API key",
        provider: "openrouter",
        method: None,
    },
    Tile {
        title: "Anthropic",
        line: "Paste an API key",
        provider: "claude",
        method: Some("api_key"),
    },
];

/// A provider's first connection method, which an account saved without one uses.
fn first_method(provider_id: &str) -> Option<&'static str> {
    find_provider(provider_id)
        .and_then(|provider| provider.methods.first())
        .map(|method| method.id)
}

impl Tile {
    /// The method the Providers flow opens at: the tile's, or the provider's only one.
    fn method_id(&self) -> Option<&'static str> {
        self.method.or_else(|| first_method(self.provider))
    }

    /// Whether the tile signs in in the browser rather than taking a key.
    fn signs_in(&self) -> bool {
        self.method_id()
            .and_then(|method| find_provider(self.provider)?.method(method))
            .is_some_and(|method| matches!(method.auth, AuthType::OAuth { .. }))
    }

    /// Whether an account is this tile's: its provider, and its method where the provider has
    /// several. An empty saved method is the provider's first.
    fn has(&self, account: &ProviderAccountView) -> bool {
        if account.provider_id != self.provider {
            return false;
        }
        let Some(method) = self.method else {
            return true;
        };
        let saved = if account.method.is_empty() {
            first_method(self.provider).unwrap_or("")
        } else {
            account.method.as_str()
        };
        saved == method
    }
}

/// One model card: a conversation model of a signed-in account.
#[derive(Clone, Debug, PartialEq)]
struct ModelOption {
    provider_id: String,
    account_id: String,
    model_id: String,
    protocol: ModelProtocol,
    label: String,
    line: String,
    /// The effort levels it lists, without Default.
    efforts: Vec<ThinkingVariant>,
}

impl ModelOption {
    fn selection(&self) -> ModelSelection {
        ModelSelection::Direct {
            provider_id: self.provider_id.clone(),
            account_id: self.account_id.clone(),
            model_id: self.model_id.clone(),
            protocol: self.protocol,
        }
    }

    fn is(&self, provider_id: &str, account_id: &str, model_id: &str) -> bool {
        self.provider_id == provider_id
            && self.account_id == account_id
            && self.model_id == model_id
    }
}

/// One plain line per model card, as the mock has them; any other shows its provider.
fn model_blurb(label: &str, provider_id: &str) -> String {
    match label {
        "Claude Opus 5.5" => "Most capable, for hard work".into(),
        "Claude Sonnet 5.5" => "Fast, for everyday work".into(),
        "Claude Fable 5.1" => "Careful, for long tasks".into(),
        "Claude Haiku 5.5" => "Fastest, for small tasks".into(),
        _ => provider_name(provider_id),
    }
}

/// The models of the signed-in accounts, each once, leaving out models on their way out.
fn model_options(catalogs: &Catalogs, connected: &[(String, String)]) -> Vec<ModelOption> {
    let mut options: Vec<ModelOption> = Vec::new();
    for catalog in catalogs.accounts.iter().filter(|catalog| {
        connected.iter().any(|(provider, account)| {
            *provider == catalog.provider_id && *account == catalog.account_id
        })
    }) {
        for model in catalog
            .models
            .iter()
            .filter(|model| model.is_conversation())
        {
            let leaving = matches!(
                model.capabilities.lifecycle_status.value(),
                Some(
                    ModelLifecycleStatus::Deprecated
                        | ModelLifecycleStatus::Retired
                        | ModelLifecycleStatus::Unavailable
                )
            );
            let listed = options.iter().any(|option| {
                option.provider_id == catalog.provider_id && option.model_id == model.id
            });
            if leaving || listed {
                continue;
            }
            let label = model_name(&model.label, &model.id).to_owned();
            options.push(ModelOption {
                line: model_blurb(&label, &catalog.provider_id),
                label,
                provider_id: catalog.provider_id.clone(),
                account_id: catalog.account_id.clone(),
                model_id: model.id.clone(),
                protocol: model.protocol,
                efforts: reasoning(&model.capabilities)
                    .iter()
                    .copied()
                    .filter(|level| *level != ThinkingVariant::Default)
                    .collect(),
            });
        }
    }
    options
}

/// The effort a model starts with: the one picked when the model lists it, else Medium or the
/// model's first. A model without levels has none.
fn effort_for(efforts: &[ThinkingVariant], picked: ThinkingVariant) -> ThinkingVariant {
    if efforts.is_empty() {
        ThinkingVariant::Default
    } else if efforts.contains(&picked) {
        picked
    } else {
        shown_effort(ThinkingVariant::Default, efforts)
    }
}

/// The access levels as setup offers them: the composer's names and the mock's longer lines.
const ACCESS: [(AccessScope, &str, &str, &str); 4] = [
    (
        AccessScope::ReadOnly,
        "Read only",
        "Reads the project and answers. Changes nothing.",
        icons::KIT_EYE,
    ),
    (
        AccessScope::WorkspaceWrite,
        "Workspace write",
        "Edits and runs commands inside the project. Can't touch anything outside it.",
        icons::KIT_EDIT,
    ),
    (
        AccessScope::AutoReview,
        "Auto-review",
        "Runs without a sandbox. A reviewer agent blocks risky commands.",
        icons::KIT_SHIELD_CHECK,
    ),
    (
        AccessScope::FullAccess,
        "Full access",
        "Anything on this machine. No sandbox.",
        icons::KIT_BOLT,
    ),
];

fn access_entry(scope: AccessScope) -> (AccessScope, &'static str, &'static str, &'static str) {
    ACCESS
        .into_iter()
        .find(|(level, ..)| *level == scope)
        .unwrap_or(ACCESS[1])
}

/// A folder found or picked during setup. A ticked one becomes a project when setup finishes.
struct Folder {
    name: String,
    path: String,
    /// "Git · changed today" for a folder found on this machine, "Chosen just now" for one picked.
    line: String,
}

/// What a found folder's row says beside its path, as the mock's suggested folders.
fn found_line(git: bool, modified_at: Option<i64>, now: i64) -> String {
    let changed = modified_at.map(|at| {
        let days = (now - at).max(0) / 86_400;
        match days {
            0 => "today".to_owned(),
            1 => "yesterday".to_owned(),
            2..=6 => format!("{days} days ago"),
            7..=13 => "last week".to_owned(),
            14..=29 => format!("{} weeks ago", days / 7),
            30..=59 => "last month".to_owned(),
            60..=364 => format!("{} months ago", days / 30),
            _ => "over a year ago".to_owned(),
        }
    });
    match (git, changed) {
        (true, Some(changed)) => format!("Git · changed {changed}"),
        (true, None) => "Git".to_owned(),
        (false, Some(changed)) => format!("Changed {changed}"),
        (false, None) => String::new(),
    }
}

/// A path as people write it, with the home folder as ~.
fn shown_path(path: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && path.starts_with(&home) => {
            format!("~{}", &path[home.len()..])
        }
        _ => path.to_owned(),
    }
}

/// Whether any account on this machine has its sign-in or key, or None when an account list
/// can't be read. Setup opens at launch when none has.
pub(crate) async fn any_signed_in(connection: &NativeConnection) -> Option<bool> {
    let mut read_all = true;
    for provider in all_providers() {
        match connection
            .list_provider_accounts(provider.id.to_owned())
            .await
        {
            Ok(accounts) if accounts.iter().any(|account| account.credential_present) => {
                return Some(true)
            }
            Ok(_) => {}
            Err(_) => read_all = false,
        }
    }
    read_all.then_some(false)
}

/// The chosen model becomes the machine's default for new chats, with its effort. The default
/// agent stays as it was.
async fn save_default(
    connection: &NativeConnection,
    model: ModelOption,
    effort: ThinkingVariant,
) -> Result<(), ClientError> {
    let mut configuration = connection.load_configuration().await?;
    let agent_id = configuration
        .default_runtime
        .as_ref()
        .map(|default| default.agent_id.clone())
        .filter(|id| !id.is_empty())
        .or_else(|| {
            default_main_agent_id(
                configuration
                    .agents
                    .iter()
                    .map(|agent| (agent.id.as_str(), agent.is_main_agent)),
            )
            .map(str::to_owned)
        })
        .unwrap_or_default();
    let model_selection = Some(model.selection());
    configuration.default_runtime = Some(DefaultRuntimeSelection {
        model_selection,
        agent_id,
        provider_id: model.provider_id,
        model_id: model.model_id,
        thinking_variant: effort,
    });
    connection
        .save_configuration(configuration)
        .await
        .map(|_| ())
}

pub struct Setup {
    session: Session,
    live: Entity<Live>,
    step: Step,
    /// 1 going forward, -1 going back: the next step slides in from that side.
    direction: f32,
    /// Bumped on each move, so the slide plays again.
    moves: usize,
    focus: FocusHandle,
    focus_pending: bool,
    /// The Providers page in its flow-only mode: the tiles open its sign-in and key flows.
    providers: Entity<ProvidersPage>,
    /// The signed-in accounts the model list was read for.
    connected_key: Vec<(String, String)>,
    configuration: Option<Configuration>,
    /// The machine serving this app, as the backend names it: its name and system.
    machine: Option<(String, String)>,
    /// The devices paired with this machine; the ones still allowed show as its machines.
    devices: Vec<PairedDevice>,
    devices_read: Option<Task<()>>,
    /// While the pairing code shows, the devices are read again now and then.
    devices_watch: Option<Task<()>>,
    pairing: bool,
    pair_code: Option<SetupPairingCode>,
    pair_read: Option<Task<()>>,
    /// This machine's projects, which count as picked.
    projects: Vec<StoredProject>,
    folders: Vec<Folder>,
    picked_folders: Vec<String>,
    /// The SSH keys found on this machine; None until they are read.
    keys: Option<Vec<SshKeyCandidate>>,
    picked_keys: Vec<String>,
    models: Option<Vec<ModelOption>>,
    models_read: Option<Task<()>>,
    models_pending: bool,
    /// The chosen model as provider, account and model; None takes the first card.
    model: Option<(String, String, String)>,
    effort: ThinkingVariant,
    all_models: bool,
    access: AccessScope,
    /// Saving and closing: the buttons wait.
    finishing: bool,
    reads: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SetupEvent> for Setup {}

impl Setup {
    pub fn new(session: Session, live: Entity<Live>, cx: &mut Context<Self>) -> Self {
        let providers = cx.new(|cx| {
            let mut page = ProvidersPage::new(session.clone(), cx);
            page.show_flow_only();
            page.on_open(cx);
            page
        });
        let subscriptions = vec![
            cx.observe(&providers, |this, _, cx| {
                this.accounts_changed(cx);
                cx.notify();
            }),
            cx.observe(&live, |_, _, cx| cx.notify()),
        ];
        let mut setup = Self {
            session,
            live,
            step: Step::Welcome,
            direction: 1.,
            moves: 0,
            focus: cx.focus_handle(),
            focus_pending: true,
            providers,
            connected_key: Vec::new(),
            configuration: None,
            machine: None,
            devices: Vec::new(),
            devices_read: None,
            devices_watch: None,
            pairing: false,
            pair_code: None,
            pair_read: None,
            projects: Vec::new(),
            folders: Vec::new(),
            picked_folders: Vec::new(),
            keys: None,
            picked_keys: Vec::new(),
            models: None,
            models_read: None,
            models_pending: false,
            model: None,
            effort: ThinkingVariant::Default,
            all_models: false,
            access: prefs::current().access,
            finishing: false,
            reads: Vec::new(),
            _subscriptions: subscriptions,
        };
        setup.read_machine(cx);
        setup
    }

    pub(crate) fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// The machine's name, system and default model, its devices, its projects and the SSH keys
    /// it has.
    fn read_machine(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        self.read(
            cx,
            async move { connection.setup_status().await },
            |setup, result| {
                if let Ok(state) = result {
                    setup.machine = Some((state.machine_name, state.machine_os));
                }
            },
        );
        self.read_devices(cx);
        let connection = self.session.connection.clone();
        self.read(
            cx,
            async move { connection.load_configuration().await },
            |setup, result| {
                if let Ok(configuration) = result {
                    setup.configuration = Some(configuration);
                    setup.settle_model();
                }
            },
        );
        let connection = self.session.connection.clone();
        self.read(
            cx,
            async move { connection.list_projects().await },
            |setup, result| {
                if let Ok(projects) = result {
                    setup.projects = projects;
                }
            },
        );
        let connection = self.session.connection.clone();
        self.read(
            cx,
            async move { connection.suggest_project_folders().await },
            |setup, result| {
                // Folders found on this machine come first and start unticked. A failed read
                // finds none, quietly.
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |since| since.as_secs() as i64);
                let found: Vec<Folder> = result
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|found| !setup.folders.iter().any(|folder| folder.path == found.path))
                    .map(|found| Folder {
                        line: found_line(found.git, found.modified_at, now),
                        name: found.name,
                        path: found.path,
                    })
                    .collect();
                setup.folders.splice(0..0, found);
            },
        );
        let connection = self.session.connection.clone();
        self.read(
            cx,
            async move { connection.list_ssh_keys().await },
            |setup, result| {
                // The keys found start ticked. A failed read finds none, quietly.
                let keys = result.unwrap_or_default();
                setup.picked_keys = keys.iter().map(|key| key.path.clone()).collect();
                setup.keys = Some(keys);
            },
        );
    }

    /// The paired devices. A failed read keeps the list it had, quietly.
    fn read_devices(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move { connection.paired_devices().await });
        self.devices_read = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |setup, cx| {
                setup.devices_read = None;
                if let Ok(devices) = result {
                    setup.devices = devices;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// While the pairing code shows, a machine that pairs with it appears within a few seconds.
    fn watch_devices(&mut self, cx: &mut Context<Self>) {
        self.devices_watch = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(DEVICE_POLL).await;
            let watching = this
                .update(cx, |setup, cx| {
                    if setup.pairing && setup.devices_read.is_none() {
                        setup.read_devices(cx);
                    }
                    setup.pairing
                })
                .unwrap_or(false);
            if !watching {
                break;
            }
        }));
    }

    fn read<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        work: impl std::future::Future<Output = T> + Send + 'static,
        done: impl FnOnce(&mut Self, T) + 'static,
    ) {
        let request = net::spawn(cx, work);
        self.reads.push(cx.spawn(async move |this, cx| {
            let value = request.await;
            this.update(cx, |setup, cx| {
                done(setup, value);
                cx.notify();
            })
            .ok();
        }));
    }

    /// The signed-in, enabled accounts the Providers flow has read.
    fn connected(&self, cx: &gpui::App) -> Vec<ProviderAccountView> {
        self.providers
            .read(cx)
            .signed_in()
            .into_iter()
            .filter(|account| account.enabled)
            .collect()
    }

    /// An account signed in or out: the model list is read again for the new accounts.
    fn accounts_changed(&mut self, cx: &mut Context<Self>) {
        let mut key: Vec<(String, String)> = self
            .connected(cx)
            .into_iter()
            .map(|account| (account.provider_id, account.id))
            .collect();
        key.sort();
        if key == self.connected_key {
            return;
        }
        self.connected_key = key;
        self.models = None;
        if matches!(self.step, Step::Model | Step::Ready) {
            self.read_models(cx);
        }
    }

    fn read_models(&mut self, cx: &mut Context<Self>) {
        if self.models_read.is_some() {
            self.models_pending = true;
            return;
        }
        let connection = self.session.connection.clone();
        let connected = self.connected_key.clone();
        let request = net::spawn(cx, async move {
            read_catalogs(&connection)
                .await
                .map(|catalogs| model_options(&catalogs, &connected))
        });
        self.models_read = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |setup, cx| {
                setup.models_read = None;
                match result {
                    Ok(options) => {
                        setup.models = Some(options);
                        setup.settle_model();
                    }
                    // A failed read shows no cards; the account step can still connect one.
                    Err(_) => {
                        setup.models.get_or_insert_with(Vec::new);
                    }
                }
                if std::mem::take(&mut setup.models_pending) {
                    setup.read_models(cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Keeps the chosen model when it is still listed, else takes the saved default, else the
    /// first card, and an effort that model lists.
    fn settle_model(&mut self) {
        let Some(models) = &self.models else {
            return;
        };
        let kept = self.model.as_ref().and_then(|(provider, account, model)| {
            models
                .iter()
                .find(|option| option.is(provider, account, model))
        });
        let saved = self
            .configuration
            .as_ref()
            .and_then(|configuration| configuration.default_runtime.as_ref());
        let default = saved.and_then(|saved| match &saved.model_selection {
            Some(ModelSelection::Direct {
                provider_id,
                account_id,
                model_id,
                ..
            }) => models
                .iter()
                .find(|option| option.is(provider_id, account_id, model_id)),
            _ => None,
        });
        let first_pick = kept.is_none();
        let Some(chosen) = kept.or(default).or(models.first()).cloned() else {
            self.model = None;
            return;
        };
        // The saved default brings its saved effort the first time it is picked.
        if first_pick && default.is_some_and(|default| *default == chosen) {
            if let Some(saved) = saved {
                self.effort = saved.thinking_variant;
            }
        }
        self.effort = effort_for(&chosen.efforts, self.effort);
        self.model = Some((chosen.provider_id, chosen.account_id, chosen.model_id));
    }

    fn chosen_model(&self) -> Option<&ModelOption> {
        let models = self.models.as_ref()?;
        let (provider, account, model) = self.model.as_ref()?;
        models
            .iter()
            .find(|option| option.is(provider, account, model))
    }

    fn go(&mut self, step: Step, cx: &mut Context<Self>) {
        let forward = match (step.index(), self.step.index()) {
            (Some(to), Some(from)) => to >= from,
            (Some(_), None) => true,
            (None, _) => false,
        };
        self.direction = if forward { 1. } else { -1. };
        self.step = step;
        self.moves += 1;
        if matches!(step, Step::Model | Step::Ready) && self.models.is_none() {
            self.read_models(cx);
        }
        cx.notify();
    }

    fn can_continue(&self, cx: &gpui::App) -> bool {
        self.step != Step::Account || !self.connected(cx).is_empty()
    }

    fn primary(&self) -> &'static str {
        primary_label(
            self.step,
            self.picked_folders.len(),
            self.projects.len(),
            self.picked_keys.len(),
        )
    }

    fn next(&mut self, cx: &mut Context<Self>) {
        if self.finishing || !self.can_continue(cx) {
            return;
        }
        match self.step {
            Step::Welcome => self.go(STEPS[0], cx),
            Step::Ready => self.finish(cx),
            step => {
                if let Some(index) = step.index() {
                    self.go(STEPS[index + 1], cx);
                }
            }
        }
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        if self.finishing {
            return;
        }
        match self.step.index() {
            Some(0) => self.go(Step::Welcome, cx),
            Some(index) => self.go(STEPS[index - 1], cx),
            None => {}
        }
    }

    /// A tile opens the Providers flow at its method: the browser sign-in or the key form.
    fn connect(&mut self, tile: usize, cx: &mut Context<Self>) {
        let Some(tile) = TILES.get(tile) else {
            return;
        };
        let (provider, method) = (tile.provider, tile.method_id());
        self.providers
            .update(cx, |page, cx| page.start_add(provider, method, cx));
    }

    fn toggle_pairing(&mut self, cx: &mut Context<Self>) {
        self.pairing = !self.pairing;
        if self.pairing {
            self.watch_devices(cx);
        } else {
            self.devices_watch = None;
        }
        if self.pairing && self.pair_code.is_none() && self.pair_read.is_none() {
            let connection = self.session.connection.clone();
            let request = net::spawn(
                cx,
                async move { connection.create_setup_pairing_code().await },
            );
            self.pair_read = Some(cx.spawn(async move |this, cx| {
                let result = request.await;
                this.update(cx, |setup, cx| {
                    setup.pair_read = None;
                    match result {
                        Ok(code) => setup.pair_code = Some(code),
                        Err(_) => {
                            setup.pairing = false;
                            crate::toast::show(PAIR_ERROR, cx);
                        }
                    }
                    cx.notify();
                })
                .ok();
            }));
        }
        cx.notify();
    }

    /// Choose a folder: the system's folder picker. Nothing is added until setup finishes.
    fn choose_folder(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                this.update(cx, |setup, cx| setup.add_folders(paths, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// A chosen or dropped folder shows ticked. A file, or a folder already listed, adds no row.
    fn add_folders(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        for path in paths.into_iter().filter(|path| path.is_dir()) {
            let Some(name) = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
            else {
                continue;
            };
            let path = path.to_string_lossy().into_owned();
            if !self.folders.iter().any(|folder| folder.path == path) {
                self.folders.push(Folder {
                    name,
                    path: path.clone(),
                    line: "Chosen just now".to_owned(),
                });
            }
            if !self.picked_folders.contains(&path) {
                self.picked_folders.push(path);
            }
        }
        cx.notify();
    }

    fn toggle_folder(&mut self, path: String, cx: &mut Context<Self>) {
        toggle(&mut self.picked_folders, path);
        cx.notify();
    }

    fn toggle_key(&mut self, path: String, cx: &mut Context<Self>) {
        toggle(&mut self.picked_keys, path);
        cx.notify();
    }

    fn choose_model(&mut self, option: ModelOption, cx: &mut Context<Self>) {
        self.effort = effort_for(&option.efforts, self.effort);
        self.model = Some((option.provider_id, option.account_id, option.model_id));
        cx.notify();
    }

    /// Start chatting: the picked folders become projects, the ticked keys this machine's
    /// secrets by name, the model the default for new chats, and the access the one new chats
    /// start with. Then setup closes, even when part of it couldn't be saved.
    fn finish(&mut self, cx: &mut Context<Self>) {
        if self.finishing {
            return;
        }
        self.finishing = true;
        let connection = self.session.connection.clone();
        let existing: Vec<&str> = self
            .projects
            .iter()
            .filter_map(|project| project.location.as_deref())
            .collect();
        let folders: Vec<(String, String)> = self
            .folders
            .iter()
            .filter(|folder| {
                self.picked_folders.contains(&folder.path)
                    && !existing.contains(&folder.path.as_str())
            })
            .map(|folder| (folder.name.clone(), folder.path.clone()))
            .collect();
        let keys: Vec<SshKeySelection> = self
            .keys
            .iter()
            .flatten()
            .filter(|key| self.picked_keys.contains(&key.path))
            .map(|key| SshKeySelection {
                path: key.path.clone(),
                name: key.suggested_name.clone(),
            })
            .collect();
        let default = self
            .chosen_model()
            .cloned()
            .map(|model| (model, self.effort));
        let access = self.access;
        let work = net::spawn(cx, async move {
            let mut failed = false;
            for (name, path) in folders {
                failed |= connection.create_project(name, Some(path)).await.is_err();
            }
            // A key already saved under its name stays as it is; the import skips it.
            if !keys.is_empty() {
                failed |= connection.import_ssh_keys(keys).await.is_err();
            }
            if let Some((model, effort)) = default {
                failed |= save_default(&connection, model, effort).await.is_err();
            }
            failed
        });
        cx.spawn(async move |this, cx| {
            let failed = work.await;
            this.update(cx, |setup, cx| {
                if failed {
                    crate::toast::show(FINISH_ERROR, cx);
                }
                setup.close(Some(access), cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Skip setup: nothing changes, and it doesn't come back on its own.
    fn skip(&mut self, cx: &mut Context<Self>) {
        if self.finishing {
            return;
        }
        self.finishing = true;
        self.close(None, cx);
        cx.notify();
    }

    /// Marks setup seen, with the access Start chatting picked, then closes it once the
    /// preferences hold it, so the new chat starts with that access.
    fn close(&mut self, access: Option<AccessScope>, cx: &mut Context<Self>) {
        prefs::set(
            cx,
            move |prefs| {
                prefs.setup_seen = true;
                if let Some(access) = access {
                    prefs.access = access;
                }
            },
            |_, result, cx| {
                if result.is_err() {
                    crate::toast::show(SEEN_ERROR, cx);
                }
                cx.emit(SetupEvent::Done);
            },
        );
    }
}

/// A paired machine's line: "Paired just now", "Paired 5m ago", "Paired Mar 3".
fn paired_line(at: i64, now: i64) -> String {
    match relative_time_ago(Some(at), now).as_str() {
        "" => "Paired".to_owned(),
        "now" => "Paired just now".to_owned(),
        ago => format!("Paired {ago}"),
    }
}

fn toggle(list: &mut Vec<String>, value: String) {
    if let Some(index) = list.iter().position(|item| *item == value) {
        list.remove(index);
    } else {
        list.push(value);
    }
}

// The mock's pieces (setup.css): cards, their logo tile and text, the check, tick box and radio.

/// Everything you pick is one of these: a 1.5px border, 14px corners, and when selected the
/// accent border, a tinted fill and a soft accent ring.
fn card(id: impl Into<ElementId>, selected: bool, active: bool, theme: Theme) -> Stateful<Div> {
    let border = if selected {
        theme.accent
    } else if active {
        motion::mix(theme.line, theme.accent, 0.6)
    } else {
        theme.line
    };
    let hover = if selected {
        theme.accent
    } else {
        motion::mix(theme.line, theme.text, 0.28)
    };
    div()
        .id(id)
        .relative()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(16.))
        .min_h(px(84.))
        .px(px(20.))
        .py(px(18.))
        .border(px(1.5))
        .border_color(border)
        .rounded(px(14.))
        .bg(if selected {
            motion::mix(theme.panel, theme.accent, 0.07)
        } else {
            theme.panel
        })
        .when(selected, |card| {
            card.shadow(vec![BoxShadow {
                color: theme.accent.opacity(0.14),
                offset: point(px(0.), px(0.)),
                blur_radius: px(0.),
                spread_radius: px(3.),
            }])
        })
        .hover(move |style| style.border_color(hover))
}

/// The pairing code as a QR code (mock PairCode.svelte): dark modules on a white 132px square
/// with a two-module margin. Each row's run of dark modules is one quad on whole device pixels,
/// so neighbours never show a seam.
fn pairing_qr(code: &str) -> Option<Div> {
    use qrcodegen::{QrCode, QrCodeEcc};
    let qr = QrCode::encode_text(code, QrCodeEcc::Medium).ok()?;
    let size = qr.size();
    let mut runs = Vec::new();
    for y in 0..size {
        let mut x = 0;
        while x < size {
            if !qr.get_module(x, y) {
                x += 1;
                continue;
            }
            let start = x;
            while x < size && qr.get_module(x, y) {
                x += 1;
            }
            runs.push((start, x, y));
        }
    }
    let modules = (size + 4) as f32;
    Some(
        div()
            .size(px(132.))
            .flex_none()
            .rounded(px(10.))
            .bg(gpui::white())
            .debug_selector(|| "setup-pair-qr".into())
            .child(
                gpui::canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let scale = window.scale_factor();
                        let width = f32::from(bounds.size.width);
                        let cell = ((width * scale / modules).floor() / scale).max(1. / scale);
                        let inset = (width - cell * size as f32) / 2.;
                        let left = ((f32::from(bounds.origin.x) + inset) * scale).round() / scale;
                        let top = ((f32::from(bounds.origin.y) + inset) * scale).round() / scale;
                        let ink = gpui::hsla(0., 0., 0.067, 1.);
                        for &(start, end, y) in &runs {
                            window.paint_quad(gpui::fill(
                                gpui::Bounds::new(
                                    point(
                                        gpui::px(left + cell * start as f32),
                                        gpui::px(top + cell * y as f32),
                                    ),
                                    gpui::size(
                                        gpui::px(cell * (end - start) as f32),
                                        gpui::px(cell),
                                    ),
                                ),
                                ink,
                            ));
                        }
                    },
                )
                .size_full(),
            ),
    )
}

/// erf by Abramowitz and Stegun 7.1.26 (error under 2e-7).
fn erf(x: f32) -> f32 {
    let t = 1. / (1. + 0.327_591_1 * x.abs());
    let poly = ((((1.061_405_4 * t - 1.453_152) * t + 1.421_413_7) * t - 0.284_496_74) * t
        + 0.254_829_6)
        * t;
    (1. - poly * (-x * x).exp()).copysign(x)
}

/// A soft accent ellipse centred at (x, y) that fades to nothing at reach_x and reach_y from its
/// centre, `peak` strong in the middle: the blurred shadow of a smaller ellipse. GPUI has no
/// radial gradient, and a shadow's falloff draws the same glow.
fn soft_ellipse(x: f32, y: f32, reach_x: f32, reach_y: f32, peak: f32, accent: gpui::Hsla) -> Div {
    let (core_x, core_y) = (reach_x * 0.3, reach_y * 0.3);
    let sigma = 0.28 * reach_x.min(reach_y);
    // The middle of a blurred box is weaker than its colour; make up for it.
    let centre = erf(core_x / (sigma * std::f32::consts::SQRT_2))
        * erf(core_y / (sigma * std::f32::consts::SQRT_2));
    div()
        .absolute()
        .left(gpui::px(x - core_x))
        .top(gpui::px(y - core_y))
        .w(gpui::px(core_x * 2.))
        .h(gpui::px(core_y * 2.))
        .rounded(gpui::px(core_x.min(core_y)))
        .shadow(vec![BoxShadow {
            color: accent.opacity((peak / centre.max(0.01)).min(1.)),
            offset: point(gpui::px(0.), gpui::px(0.)),
            blur_radius: gpui::px(sigma),
            spread_radius: gpui::px(0.),
        }])
}

/// The welcome screen's glow (mock .sc-glow): accent 16% in an ellipse 46% by 40% of the window
/// a little above the middle, and 7% in one 90% by 70% centred below the bottom edge, each
/// gone at 70% of its size.
fn welcome_glow(window: gpui::Size<gpui::Pixels>, theme: Theme) -> Div {
    let (w, h) = (f32::from(window.width), f32::from(window.height));
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .overflow_hidden()
        .child(soft_ellipse(
            w * 0.5,
            h * 0.42,
            w * 0.46 * 0.7,
            h * 0.4 * 0.7,
            0.16,
            theme.accent,
        ))
        .child(soft_ellipse(
            w * 0.5,
            h * 1.1,
            w * 0.9 * 0.7,
            h * 0.7 * 0.7,
            0.07,
            theme.accent,
        ))
}

/// The square behind a card's logo or icon.
fn logo_tile(content: impl IntoElement, big: bool, tint: Option<gpui::Hsla>, theme: Theme) -> Div {
    let size = if big { 52. } else { 44. };
    div()
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(if big { 13. } else { 11. }))
        .bg(tint.unwrap_or(theme.raised))
        .child(content)
}

fn provider_logo(provider_id: &str, theme: Theme) -> impl IntoElement {
    let path = match find_provider(provider_id) {
        Some(provider) => format!("providers/{}.svg", provider.id),
        None => icons::KIT_PLUG.to_owned(),
    };
    svg()
        .path(path)
        .size(px(22.))
        .flex_none()
        .text_color(theme.text)
}

fn card_text(title: impl Into<SharedString>, line: impl Into<SharedString>, theme: Theme) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(16.))
                .line_height(px(21.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .truncate()
                .child(title.into()),
        )
        .child(
            div()
                .text_size(px(13.))
                .line_height(px(19.))
                .text_color(theme.secondary)
                .child(line.into()),
        )
}

fn check(theme: Theme) -> Div {
    div()
        .size(px(24.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(theme.accent)
        .child(icons::icon(icons::KIT_CHECK, px(14.), gpui::white()))
}

fn tick_box(on: bool, theme: Theme) -> Div {
    div()
        .size(px(24.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(7.))
        .border(px(1.5))
        .border_color(if on {
            theme.accent
        } else {
            motion::mix(theme.line, theme.text, 0.3)
        })
        .when(on, |tick| {
            tick.bg(theme.accent)
                .child(icons::icon(icons::KIT_CHECK, px(14.), gpui::white()))
        })
}

fn radio(on: bool, theme: Theme) -> Div {
    let ring = div().size(px(22.)).flex_none().rounded_full();
    if on {
        ring.border(px(7.)).border_color(theme.accent)
    } else {
        ring.border(px(1.5))
            .border_color(motion::mix(theme.line, theme.text, 0.3))
    }
}

/// Two cards to a row, as the mock's grid; an odd last card keeps its half.
fn grid(cards: Vec<AnyElement>) -> Div {
    let mut rows = div().flex().flex_col().gap(px(14.));
    let mut cards = cards.into_iter();
    while let Some(first) = cards.next() {
        let second = cards.next();
        rows = rows.child(
            div()
                .flex()
                .flex_row()
                .gap(px(14.))
                .child(div().flex_1().min_w_0().child(first))
                .child(div().flex_1().min_w_0().children(second)),
        );
    }
    rows
}

fn stack() -> Div {
    div().flex().flex_col().gap(px(12.))
}

/// The mock's text button: no border, the secondary colour, a hover fill.
fn text_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    size: f32,
    weight: FontWeight,
    theme: Theme,
) -> motion::Feedback {
    motion::feedback(
        div().id(id),
        gpui::transparent_black(),
        theme.hover,
        theme.hover,
        theme.motion,
    )
    .foreground(theme.secondary, theme.text, theme.text)
    .flex_none()
    .px(px(12.))
    .py(px(8.))
    .rounded(px(8.))
    .text_size(px(size))
    .font_weight(weight)
    .cursor_pointer()
    .child(label.into())
}

/// The primary button: filled with the text colour, 32px, 13px. Off, it is raised and muted.
fn primary_button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    pending: bool,
    theme: Theme,
) -> motion::Feedback {
    let (fill, hover, ink) = if enabled {
        (
            theme.text,
            motion::mix(theme.text, theme.bg, 0.12),
            theme.bg,
        )
    } else {
        (theme.raised, theme.raised, theme.muted)
    };
    motion::feedback(div().id(id), fill, hover, hover, enabled && theme.motion)
        .foreground(ink, ink, ink)
        .flex_none()
        .h(px(32.))
        .min_w(px(96.))
        .px(px(14.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .text_size(px(13.))
        .when(enabled && !pending, |button| button.cursor_pointer())
        .child(super::layout::pending_content(
            id, label, pending, ink, theme,
        ))
}

/// The step's slide: in from 28px to the side it comes from while it fades in, over 220ms
/// eased cubicOut, as the mock's fly. Reduced motion shows it in place.
fn slide(moves: usize, direction: f32, column: Div, animate: bool) -> AnyElement {
    if !animate {
        return column.into_any_element();
    }
    column
        .relative()
        .with_animation(
            ("setup-step", moves),
            Animation::new(motion::SLOW).with_easing(motion::cubic_out),
            move |column, progress| {
                column
                    .left(px(STEP_SLIDE * direction * (1. - progress)))
                    .opacity(progress)
            },
        )
        .into_any_element()
}

fn quiet_line(text: &'static str, theme: Theme) -> Div {
    div()
        .text_size(px(13.))
        .text_color(theme.secondary)
        .child(text)
}

impl Setup {
    fn welcome(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .items_center()
            .pb(px(32.))
            .child(
                div()
                    .size(px(112.))
                    .mb(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(30.))
                    .border_1()
                    .border_color(theme.line)
                    .bg(theme.panel.opacity(0.85))
                    .shadow(vec![BoxShadow {
                        color: gpui::hsla(0., 0., 0., 0.18),
                        offset: point(px(0.), px(18.)),
                        blur_radius: px(60.),
                        spread_radius: px(0.),
                    }])
                    .child(icons::icon(icons::KANTO_MARK, px(64.), theme.text)),
            )
            .child(
                div()
                    .mb(px(10.))
                    .text_size(px(40.))
                    .line_height(px(48.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(Step::Welcome.title()),
            )
            .child(
                div()
                    .text_size(px(17.))
                    .line_height(px(26.))
                    .text_color(theme.secondary)
                    .child(Step::Welcome.line()),
            )
            .child(
                primary_button("setup-start", "Get started", true, false, theme)
                    .mt(px(40.))
                    .min_w(px(180.))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.next(cx))),
            )
    }

    fn head(&self, theme: Theme) -> Div {
        div()
            .mb(px(36.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(32.))
                    .line_height(px(38.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(self.step.title()),
            )
            .child(
                div()
                    .text_size(px(15.))
                    .line_height(px(23.))
                    .text_color(theme.secondary)
                    .child(self.step.line()),
            )
    }

    /// Accounts already connected that aren't a tile's come first, so the review never lists
    /// one this step didn't show. A tile signed in shows its account and the check; one whose
    /// browser sign-in is running says to finish there.
    fn account_step(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let connected = self.connected(cx);
        let signing = self.providers.read(cx).signing_in();
        let mut cards = Vec::new();
        for (index, account) in connected
            .iter()
            .filter(|account| !TILES.iter().any(|tile| tile.has(account)))
            .enumerate()
        {
            cards.push(
                card(("setup-account", index), true, false, theme)
                    .child(logo_tile(
                        provider_logo(&account.provider_id, theme),
                        false,
                        None,
                        theme,
                    ))
                    .child(card_text(
                        provider_name(&account.provider_id),
                        account.label.clone(),
                        theme,
                    ))
                    .child(check(theme))
                    .into_any_element(),
            );
        }
        for (index, tile) in TILES.iter().enumerate() {
            let account = connected.iter().find(|account| tile.has(account));
            let waiting = account.is_none() && tile.signs_in() && signing == Some(tile.provider);
            let line: SharedString = match account {
                Some(account) => account.label.clone().into(),
                None if waiting => "Finish in your browser".into(),
                None => tile.line.into(),
            };
            let mut tile_card = card(("setup-tile", index), account.is_some(), waiting, theme)
                .child(logo_tile(
                    provider_logo(tile.provider, theme),
                    false,
                    None,
                    theme,
                ))
                .child(card_text(tile.title, line, theme));
            if account.is_some() {
                tile_card = tile_card.child(check(theme));
            } else {
                if waiting {
                    tile_card = tile_card.child(motion::spinner(
                        ("setup-tile-wait", index),
                        theme.secondary,
                        theme.motion,
                    ));
                }
                tile_card = tile_card.cursor_pointer().on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.connect(index, cx)),
                );
            }
            cards.push(tile_card.into_any_element());
        }
        // The Providers flow draws its dialogs and any running sign-in under the tiles.
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(grid(cards))
            .child(self.providers.clone())
    }

    /// The machine serving this app, by the name the backend gives it.
    fn this_machine(&self) -> String {
        let configured = || {
            self.configuration
                .as_ref()
                .and_then(|configuration| configuration.machine_name.clone())
        };
        self.machine
            .as_ref()
            .map(|(name, _)| name.clone())
            .filter(|name| !name.trim().is_empty())
            .or_else(|| configured().filter(|name| !name.trim().is_empty()))
            .unwrap_or_else(|| machine_label(""))
    }

    /// Its system as the backend reports it; until then this computer's, which serves it on
    /// a first launch.
    fn this_os(&self) -> String {
        let os = self
            .machine
            .as_ref()
            .map(|(_, os)| os.as_str())
            .filter(|os| !os.is_empty())
            .unwrap_or(std::env::consts::OS);
        platform_label(os)
    }

    /// The other machines with their lines: the ones this app reaches, then the ones that
    /// paired with this machine, with when.
    fn other_machines(&self, cx: &gpui::App) -> Vec<(String, String)> {
        let reached = self
            .live
            .read(cx)
            .machines()
            .iter()
            .filter(|machine| machine.key.is_some())
            .map(|machine| {
                let offline = machine.online == Some(false);
                (
                    machine_label(&machine.label),
                    machine_meta(None, false, offline),
                )
            })
            .collect::<Vec<_>>();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs() as i64);
        let paired = self
            .devices
            .iter()
            .filter(|device| device.enabled)
            .map(|device| (device.name.clone(), paired_line(device.paired_at, now)));
        reached.into_iter().chain(paired).collect()
    }

    fn machine_step(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let mut machines = stack().child(
            card("setup-this-machine", true, false, theme)
                .min_h(px(92.))
                .child(logo_tile(
                    icons::icon(icons::KIT_LAPTOP, px(26.), theme.text),
                    true,
                    None,
                    theme,
                ))
                .child(card_text(self.this_machine(), self.this_os(), theme))
                .child(check(theme)),
        );
        for (index, (name, line)) in self.other_machines(cx).into_iter().enumerate() {
            machines = machines.child(
                card(("setup-machine", index), true, false, theme)
                    .min_h(px(92.))
                    .child(logo_tile(
                        icons::icon(icons::KIT_MONITOR, px(24.), theme.text),
                        true,
                        None,
                        theme,
                    ))
                    .child(card_text(name, line, theme))
                    .child(check(theme)),
            );
        }
        let turn = if self.pairing { 0.5 } else { 0. };
        let pair_head = div()
            .id("setup-pair-main")
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(16.))
            .min_h(px(84.))
            .px(px(20.))
            .py(px(18.))
            .cursor_pointer()
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_pairing(cx)))
            .child(
                div()
                    .size(px(52.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(13.))
                    .border(px(1.5))
                    .border_dashed()
                    .border_color(theme.line)
                    .child(icons::icon(icons::KIT_PLUS, px(22.), theme.secondary)),
            )
            .child(card_text(
                "Pair another machine",
                "A laptop, a server or a phone",
                theme,
            ))
            .child(
                svg()
                    .path(icons::KIT_CHEVRON)
                    .size(px(18.))
                    .flex_none()
                    .text_color(theme.muted)
                    .with_transformation(gpui::Transformation::rotate(gpui::percentage(turn))),
            );
        // The mock's PairCode: the QR code, then the code and how to use it beside it.
        let pair_body = self.pairing.then(|| {
            let body = div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(24.))
                .pt(px(4.))
                .pr(px(20.))
                .pb(px(22.))
                .pl(px(88.));
            let Some(code) = &self.pair_code else {
                return body.child(motion::spinner(
                    "setup-pair-wait",
                    theme.secondary,
                    theme.motion,
                ));
            };
            body.children(pairing_qr(&code.code)).child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .text_color(theme.secondary)
                    .child(div().font_weight(FontWeight::MEDIUM).child("Pairing code"))
                    .child(
                        div()
                            .text_size(px(28.))
                            .line_height(px(34.))
                            .font_family(theme.mono)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(code.code.clone()),
                    )
                    .child(
                        "Install Kanto on the other machine, open it and scan this, or type the \
                         code. It works for 10 minutes.",
                    ),
            )
        });
        let pair = card("setup-pair", false, self.pairing, theme)
            .flex_col()
            .gap(px(0.))
            .p(px(0.))
            .child(pair_head)
            .children(pair_body);
        machines.child(pair)
    }

    fn projects_step(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let accent = theme.accent;
        let drop = div()
            .id("setup-drop")
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .px(px(20.))
            .py(px(30.))
            .border(px(1.5))
            .border_dashed()
            .border_color(motion::mix(theme.line, theme.text, 0.22))
            .rounded(px(16.))
            .cursor_pointer()
            .hover(move |style| style.border_color(accent).bg(accent.opacity(0.06)))
            .drag_over::<ExternalPaths>(move |style, _, _, _| {
                style.border_color(accent).bg(accent.opacity(0.06))
            })
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.add_folders(paths.paths().to_vec(), cx)
            }))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.choose_folder(cx)))
            .child(
                div()
                    .size(px(52.))
                    .mb(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(14.))
                    .bg(theme.raised)
                    .child(icons::icon(icons::KIT_FOLDER_OPEN, px(26.), theme.accent)),
            )
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child("Choose a folder"),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(theme.secondary)
                    .child("or drop one here"),
            );
        let mut rows = stack();
        for (index, folder) in self.folders.iter().enumerate() {
            let on = self.picked_folders.contains(&folder.path);
            let path = folder.path.clone();
            rows = rows.child(
                card(("setup-folder", index), on, false, theme)
                    .min_h(px(76.))
                    .py(px(14.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.toggle_folder(path.clone(), cx)
                    }))
                    .child(logo_tile(
                        icons::icon(icons::KIT_FOLDER, px(20.), theme.text),
                        false,
                        None,
                        theme,
                    ))
                    .child(card_text(
                        folder.name.clone(),
                        if folder.line.is_empty() {
                            shown_path(&folder.path)
                        } else {
                            format!("{} · {}", shown_path(&folder.path), folder.line)
                        },
                        theme,
                    ))
                    .child(tick_box(on, theme)),
            );
        }
        stack().child(drop).child(rows)
    }

    fn keys_step(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let Some(keys) = &self.keys else {
            return stack().child(motion::loading("Looking for keys", theme));
        };
        if keys.is_empty() {
            return stack().child(quiet_line("No SSH keys on this machine.", theme));
        }
        let mut rows = stack();
        for (index, key) in keys.iter().enumerate() {
            let on = self.picked_keys.contains(&key.path);
            let path = key.path.clone();
            rows = rows.child(
                card(("setup-key", index), on, false, theme)
                    .min_h(px(76.))
                    .py(px(14.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.toggle_key(path.clone(), cx)
                    }))
                    .child(logo_tile(
                        icons::icon(icons::KIT_KEY, px(20.), theme.text),
                        false,
                        None,
                        theme,
                    ))
                    .child(card_text(
                        key.suggested_name.clone(),
                        shown_path(&key.path),
                        theme,
                    ))
                    .child(tick_box(on, theme)),
            );
        }
        rows
    }

    fn model_step(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let Some(models) = &self.models else {
            return stack().child(motion::loading("Loading models", theme));
        };
        if models.is_empty() {
            return stack().child(quiet_line(
                "No models yet. Connect an account first.",
                theme,
            ));
        }
        let chosen = self.chosen_model().cloned();
        let shown = if self.all_models {
            models.len()
        } else {
            FEW_MODELS
        };
        let mut cards = Vec::new();
        for (index, option) in models.iter().take(shown).enumerate() {
            let on = chosen.as_ref() == Some(option);
            let picked = option.clone();
            cards.push(
                card(("setup-model", index), on, false, theme)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.choose_model(picked.clone(), cx)
                    }))
                    .child(logo_tile(
                        provider_logo(&option.provider_id, theme),
                        false,
                        None,
                        theme,
                    ))
                    .child(card_text(option.label.clone(), option.line.clone(), theme))
                    .when(on, |model| model.child(check(theme)))
                    .into_any_element(),
            );
        }
        let mut step = div().flex().flex_col().child(grid(cards));
        if models.len() > FEW_MODELS {
            let label = if self.all_models {
                "Show fewer".to_owned()
            } else {
                format!("Show all {} models", models.len())
            };
            step = step.child(div().mt(px(10.)).flex().child(
                text_button("setup-all-models", label, 14., FontWeight::MEDIUM, theme).on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.all_models = !this.all_models;
                        cx.notify();
                    }),
                ),
            ));
        }
        // A model without effort levels has nothing to pick, so the control stays away.
        let efforts = chosen.map(|model| model.efforts).unwrap_or_default();
        if !efforts.is_empty() {
            let mut track = div()
                .flex()
                .flex_row()
                .gap(px(4.))
                .p(px(4.))
                .rounded(px(13.))
                .border(px(1.5))
                .border_color(theme.line)
                .bg(theme.panel);
            for level in efforts {
                let on = level == self.effort;
                let text = theme.text;
                track = track.child(
                    div()
                        .id(("setup-effort", level as usize))
                        .flex_1()
                        .h(px(44.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(9.))
                        .border(px(1.5))
                        .text_size(px(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .map(|button| {
                            if on {
                                button
                                    .bg(theme.raised)
                                    .text_color(theme.text)
                                    .border_color(theme.accent)
                                    .shadow(vec![BoxShadow {
                                        color: gpui::hsla(0., 0., 0., 0.165),
                                        offset: point(px(0.), px(1.)),
                                        blur_radius: px(3.),
                                        spread_radius: px(0.),
                                    }])
                            } else {
                                button
                                    .border_color(gpui::transparent_black())
                                    .text_color(theme.secondary)
                                    .hover(move |style| style.text_color(text))
                            }
                        })
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.effort = level;
                            cx.notify();
                        }))
                        .child(level.label()),
                );
            }
            step = step.child(
                div()
                    .mt(px(32.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.secondary)
                            .child("Effort"),
                    )
                    .child(track),
            );
        }
        step
    }

    fn access_step(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let mut rows = stack();
        for (scope, label, line, icon) in ACCESS {
            let on = self.access == scope;
            rows = rows.child(
                card(("setup-access", scope as usize), on, false, theme)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.access = scope;
                        cx.notify();
                    }))
                    .child(logo_tile(
                        icons::icon(icon, px(20.), if on { theme.accent } else { theme.text }),
                        false,
                        on.then(|| motion::mix(theme.raised, theme.accent, 0.18)),
                        theme,
                    ))
                    .child(card_text(label, line, theme))
                    .child(radio(on, theme)),
            );
        }
        rows
    }

    /// One big row per choice, each with Change back to its step.
    fn ready_step(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        fn or(value: String, empty: &str) -> String {
            if value.is_empty() {
                empty.to_owned()
            } else {
                value
            }
        }
        let accounts = self
            .connected(cx)
            .iter()
            .map(|account| {
                format!(
                    "{} · {}",
                    provider_name(&account.provider_id),
                    account.label
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let machines = std::iter::once(self.this_machine())
            .chain(self.other_machines(cx).into_iter().map(|(name, _)| name))
            .collect::<Vec<_>>()
            .join(", ");
        let projects = self
            .projects
            .iter()
            .map(|project| project.title.clone())
            .chain(
                self.folders
                    .iter()
                    .filter(|folder| self.picked_folders.contains(&folder.path))
                    .map(|folder| folder.name.clone()),
            )
            .collect::<Vec<_>>()
            .join(", ");
        let keys = self
            .keys
            .iter()
            .flatten()
            .filter(|key| self.picked_keys.contains(&key.path))
            .map(|key| key.suggested_name.clone())
            .collect::<Vec<_>>()
            .join(", ");
        let model = match self.chosen_model() {
            Some(model) if self.effort != ThinkingVariant::Default => format!(
                "{} · {} effort",
                model.label,
                self.effort.label().to_lowercase()
            ),
            Some(model) => model.label.clone(),
            None => String::new(),
        };
        let (_, access, _, access_icon) = access_entry(self.access);
        let rows = [
            (
                Step::Account,
                icons::KIT_PLUG,
                "Model account",
                or(accounts, "None yet"),
            ),
            (Step::Machine, icons::KIT_LAPTOP, "Machines", machines),
            (
                Step::Projects,
                icons::KIT_FOLDER,
                "Projects",
                or(projects, "None yet"),
            ),
            (Step::Keys, icons::KIT_KEY, "SSH keys", or(keys, "None")),
            (
                Step::Model,
                icons::KIT_BRAIN,
                "Model",
                or(model, "None yet"),
            ),
            (Step::Access, access_icon, "Access", access.to_owned()),
        ];
        let mut summary = div()
            .flex()
            .flex_col()
            .border(px(1.5))
            .border_color(theme.line)
            .rounded(px(16.))
            .bg(theme.panel)
            .overflow_hidden();
        for (index, (step, icon, label, value)) in rows.into_iter().enumerate() {
            summary = summary.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(16.))
                    .min_h(px(80.))
                    .py(px(14.))
                    .pl(px(20.))
                    .pr(px(16.))
                    .when(index > 0, |row| row.border_t_1().border_color(theme.line))
                    .child(logo_tile(
                        icons::icon(icon, px(20.), theme.text),
                        false,
                        None,
                        theme,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(theme.secondary)
                                    .child(label),
                            )
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .line_height(px(20.))
                                    .font_weight(FontWeight(550.))
                                    .text_color(theme.text)
                                    .truncate()
                                    .child(value),
                            ),
                    )
                    .child(
                        text_button(
                            ("setup-change", index),
                            "Change",
                            14.,
                            FontWeight::MEDIUM,
                            theme,
                        )
                        .on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| this.go(step, cx)),
                        ),
                    ),
            );
        }
        summary
    }
}

impl Render for Setup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus);
        }
        let welcome = self.step == Step::Welcome;
        let viewport = window.viewport_size();
        let animate = theme.motion && !prefs::reduces_motion();
        let body = match self.step {
            Step::Welcome => self.welcome(theme, cx),
            step => {
                let content = match step {
                    Step::Account => self.account_step(theme, cx),
                    Step::Machine => self.machine_step(theme, cx),
                    Step::Projects => self.projects_step(theme, cx),
                    Step::Keys => self.keys_step(theme, cx),
                    Step::Model => self.model_step(theme, cx),
                    Step::Access => self.access_step(theme, cx),
                    _ => self.ready_step(theme, cx),
                };
                div().child(self.head(theme)).child(content)
            }
        };
        let column = div()
            .w_full()
            .max_w(px(COLUMN))
            .pt(px(48.))
            .pb(px(72.))
            .child(body);
        let top = div()
            .flex_none()
            .h(px(64.))
            .px(px(28.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.))
                    .child(icons::icon(icons::KANTO_MARK, px(22.), theme.text))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight(650.))
                            .text_color(theme.text)
                            .child("Kanto"),
                    ),
            )
            .child(div().flex_1())
            .child(
                text_button("setup-skip", "Skip setup", 13., FontWeight::NORMAL, theme)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.skip(cx))),
            );
        let progress = self.step.index().map(|current| {
            let done = motion::mix(theme.line, theme.accent, 0.55);
            let mut bar = div()
                .w_full()
                .max_w(px(COLUMN))
                .mt(px(4.))
                .flex()
                .flex_row()
                .gap(px(6.));
            for index in 0..STEPS.len() {
                let fill = if index < current {
                    done
                } else if index == current {
                    theme.accent
                } else {
                    theme.line
                };
                bar = bar.child(div().flex_1().h(px(4.)).rounded(px(4.)).bg(fill));
            }
            div()
                .flex_none()
                .px(px(24.))
                .flex()
                .justify_center()
                .child(bar)
        });
        let footer = (!welcome).then(|| {
            let enabled = self.can_continue(cx);
            div()
                .flex_none()
                .pt(px(18.))
                .px(px(24.))
                .pb(px(30.))
                .flex()
                .justify_center()
                .child(
                    div()
                        .w_full()
                        .max_w(px(COLUMN))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            text_button("setup-back", "Back", 14., FontWeight::MEDIUM, theme)
                                .ml(px(-12.))
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.back(cx))),
                        )
                        .child(div().flex_1())
                        .child(
                            primary_button(
                                "setup-primary",
                                self.primary(),
                                enabled,
                                self.finishing,
                                theme,
                            )
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.next(cx))),
                        ),
                )
        });
        // The column scrolls when a step runs long; the top and the footer never do.
        let main = div()
            .id("setup-main")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(24.))
            .child(
                div()
                    .min_h(gpui::relative(1.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(slide(self.moves, self.direction, column, animate)),
            );
        div()
            .id("setup")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                if key == "escape" {
                    // Escape closes the Providers flow's dialog; setup itself stays.
                    cx.stop_propagation();
                    this.providers.update(cx, |page, cx| {
                        page.dismiss_dialog(cx);
                    });
                } else if key == "enter"
                    && !event.keystroke.modifiers.modified()
                    && this.focus.is_focused(window)
                    && !this.providers.read(cx).flow_open()
                {
                    // Enter continues unless typing goes somewhere else.
                    cx.stop_propagation();
                    this.next(cx);
                }
            }))
            .flex()
            .flex_col()
            .bg(theme.bg)
            .text_size(px(14.))
            .text_color(theme.text)
            .children(welcome.then(|| welcome_glow(viewport, theme)))
            .child(top)
            .children(progress)
            .child(main)
            .children(footer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_primary_button_says_skip_only_where_nothing_is_picked() {
        assert_eq!(primary_label(Step::Account, 0, 0, 0), "Continue");
        assert_eq!(primary_label(Step::Projects, 0, 0, 2), "Skip for now");
        assert_eq!(primary_label(Step::Projects, 1, 0, 0), "Continue");
        assert_eq!(primary_label(Step::Projects, 0, 3, 0), "Continue");
        assert_eq!(primary_label(Step::Keys, 4, 4, 0), "Skip for now");
        assert_eq!(primary_label(Step::Keys, 0, 0, 1), "Continue");
        assert_eq!(primary_label(Step::Ready, 0, 0, 0), "Start chatting");
    }

    #[test]
    fn the_steps_run_in_the_mocks_order_with_its_copy() {
        assert_eq!(
            STEPS,
            [
                Step::Account,
                Step::Machine,
                Step::Projects,
                Step::Keys,
                Step::Model,
                Step::Access,
                Step::Ready
            ]
        );
        assert_eq!(Step::Welcome.index(), None);
        assert_eq!(Step::Keys.title(), "Your SSH keys");
        assert_eq!(
            Step::Keys.line(),
            "Found on this machine. Agents use them by name and never see them."
        );
    }

    #[test]
    fn a_model_keeps_a_listed_effort_and_otherwise_starts_at_medium_or_its_first() {
        use ThinkingVariant::*;
        assert_eq!(effort_for(&[], High), Default);
        assert_eq!(effort_for(&[Low, Medium, High], High), High);
        assert_eq!(effort_for(&[Low, Medium, High], Max), Medium);
        assert_eq!(effort_for(&[Low, High], Default), Low);
    }

    #[test]
    fn every_tile_opens_a_method_its_provider_has() {
        for tile in &TILES {
            let provider = find_provider(tile.provider).expect(tile.provider);
            let method = tile.method_id().expect(tile.title);
            assert!(
                provider.method(method).is_some(),
                "{} {}",
                tile.title,
                method
            );
        }
        assert!(TILES[0].signs_in());
        assert!(!TILES[5].signs_in());
    }

    #[test]
    fn a_paired_machine_says_when_it_paired() {
        assert_eq!(paired_line(1_000, 1_030), "Paired just now");
        assert_eq!(paired_line(1_000, 1_300), "Paired 5m ago");
        assert_eq!(paired_line(0, 1_300), "Paired");
    }

    #[test]
    fn a_found_folder_says_whether_it_is_git_and_when_it_changed() {
        let now = 100 * 86_400;
        assert_eq!(found_line(true, Some(now - 60), now), "Git · changed today");
        assert_eq!(
            found_line(true, Some(now - 86_400), now),
            "Git · changed yesterday"
        );
        assert_eq!(
            found_line(false, Some(now - 8 * 86_400), now),
            "Changed last week"
        );
        assert_eq!(found_line(true, None, now), "Git");
        assert_eq!(found_line(false, None, now), "");
    }

    #[test]
    fn a_path_under_home_shows_with_a_tilde() {
        if let Ok(home) = std::env::var("HOME") {
            if !home.is_empty() && home != "/" {
                assert_eq!(shown_path(&format!("{home}/code/kanto")), "~/code/kanto");
            }
        }
        assert_eq!(shown_path("/srv/data"), "/srv/data");
    }
}
