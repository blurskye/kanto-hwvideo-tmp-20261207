//! Setup: a full-window flow, one decision per screen (the mock's `lib/setup`).
//! It opens on the first launch on this device (an upgraded install sees it
//! once), on any launch while no account holds a credential, and from
//! Settings › Run setup again. Nothing is created until Start chatting; Skip setup changes nothing.
//! This device remembers that you finished or skipped it, and the machine
//! records the outcome too.
use crate::features::settings::access::{use_pairing_expiry, PairingTicket};
use crate::features::settings::kit::SkIcon;
use crate::models::AppState;
use crate::primitives::controls::{Button, Div, Form, Input};
use dioxus::html::HasFileData;
use dioxus::prelude::*;
use kanto_client::connection::ClientError;
use kanto_client::machines::MachinesConnection;
use kanto_client::projects::ProjectConnection;
use kanto_client::secrets::SecretsConnection;
use kanto_client::setup::SetupConnection;
use kanto_contracts::conversations::sessions::DefaultRuntimeSelection;
use kanto_contracts::machines::{PairedDevice, SETUP_PAIRING_CODE_TTL_SECONDS};
use kanto_contracts::projects::ProjectTarget;
use kanto_contracts::providers::{inventory::find_provider, ThinkingVariant};
use kanto_contracts::runs::access::AccessScope;
use kanto_contracts::secrets::{SshKeyCandidate, SshKeySelection};
use kanto_contracts::setup::{SetupDefaults, SetupOutcome, SetupState, SuggestedProjectFolder};

pub(crate) const STYLE: &str = include_str!("setup/setup.css");

/// Whether setup is showing. Provided once at the app root.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Setup {
    pub(crate) open: Signal<bool>,
}

/// At the app root: opens setup on a device that has never finished or
/// skipped it, and whenever no account on the machine holds a credential.
pub(crate) fn provide(app: Signal<AppState>) -> Setup {
    let open = use_signal(|| false);
    let setup = use_context_provider(|| Setup { open });
    use_effect(move || {
        let source = crate::features::run_view::capture(app);
        source.clone().spawn(async move {
            if source.revalidate_runtime().await.is_err() {
                return;
            }
            if seen_here().await && has_credential(&source).await {
                return;
            }
            if source.runtime_current() {
                let mut open = open;
                open.set(true);
            }
        });
    });
    setup
}

/// Whether some account on the machine holds a credential. A failed read
/// counts as yes, so a hiccup never opens setup.
async fn has_credential(source: &crate::features::run_view::Source) -> bool {
    use futures_util::{StreamExt, TryStreamExt};
    use kanto_client::providers::ProviderAccountsConnection as _;
    let Ok(endpoint) = source.endpoint().cloned() else {
        return true;
    };
    let accounts: Result<Vec<Vec<_>>, ClientError> =
        futures_util::stream::iter(kanto_contracts::providers::inventory::all_providers())
            .map(|provider| endpoint.list_provider_accounts(provider.id.into()))
            .buffered(4)
            .try_collect()
            .await;
    accounts.map_or(true, |accounts| {
        accounts
            .into_iter()
            .flatten()
            .any(|account| account.credential_present)
    })
}

/// The machine's system as people say it: "Linux", "macOS", "Windows".
pub(crate) fn os_label(os: &str) -> Option<String> {
    let known = match os.trim() {
        "" => return None,
        "linux" => "Linux",
        "macos" => "macOS",
        "windows" => "Windows",
        "android" => "Android",
        "ios" => "iOS",
        "freebsd" => "FreeBSD",
        other => {
            let mut chars = other.chars();
            let first = chars.next()?;
            return Some(first.to_uppercase().chain(chars).collect());
        }
    };
    Some(known.to_owned())
}

/// A paired machine's line: "Paired just now", "Paired 4m ago", "Paired Nov 21".
fn paired_line(paired_at: i64, now: i64) -> String {
    match crate::features::attention::needs::ago(paired_at, now).as_str() {
        "now" => "Paired just now".to_owned(),
        "Unknown" => "Paired".to_owned(),
        when => format!("Paired {when}"),
    }
}

/// Whether this device has finished or skipped setup before.
async fn seen_here() -> bool {
    use crate::platform::device_preferences::{load, Record};
    matches!(load(Record::SetupSeen).await, Ok(Some(raw)) if raw == "true")
}

/// Remembers on this device that setup was finished or skipped. A failed write
/// only means setup may open once more.
async fn remember_seen() {
    use crate::platform::device_preferences::{load, save, Record};
    let previous = load(Record::SetupSeen).await.ok().flatten();
    if previous.as_deref() != Some("true") {
        let _ = save(Record::SetupSeen, previous, "true".to_owned()).await;
    }
}

/// Settings › Run setup again: forgets the recorded outcome, then opens setup.
pub(crate) fn again(app: Signal<AppState>) {
    let Some(setup) = try_consume_context::<Setup>() else {
        return;
    };
    let source = crate::features::run_view::capture(app);
    source.clone().spawn(async move {
        let result = async {
            source.revalidate_runtime().await?;
            source.endpoint()?.reset_setup().await
        }
        .await;
        if !source.runtime_current() {
            return;
        }
        match result {
            Ok(()) => {
                let mut open = setup.open;
                open.set(true);
            }
            Err(_) => crate::features::notice::show(app, "Couldn’t start setup again."),
        }
    });
}

/// Mounted beside the router: the flow while setup is open.
#[component]
pub(crate) fn Host(app: Signal<AppState>) -> Element {
    let setup = use_context::<Setup>();
    if !(setup.open)() {
        return rsx! {};
    }
    rsx! { Flow { app, setup } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Welcome,
    Account,
    Machine,
    Projects,
    Keys,
    Model,
    Access,
    Ready,
}

pub(crate) const STEPS: [Step; 7] = [
    Step::Account,
    Step::Machine,
    Step::Projects,
    Step::Keys,
    Step::Model,
    Step::Access,
    Step::Ready,
];

impl Step {
    pub(crate) fn index(self) -> Option<usize> {
        STEPS.iter().position(|step| *step == self)
    }
    pub(crate) fn next(self) -> Step {
        match self.index() {
            None => STEPS[0],
            Some(index) => STEPS.get(index + 1).copied().unwrap_or(Step::Ready),
        }
    }
    pub(crate) fn back(self) -> Step {
        match self.index() {
            None | Some(0) => Step::Welcome,
            Some(index) => STEPS[index - 1],
        }
    }
    pub(crate) fn title(self) -> &'static str {
        match self {
            Step::Welcome => "Welcome to Kanto",
            Step::Account => "Connect a model account",
            Step::Machine => "Your machines",
            Step::Projects => "Pick your projects",
            Step::Keys => "Your SSH keys",
            Step::Model => "Choose a model",
            Step::Access => "How much can agents do?",
            Step::Ready => "Review your setup",
        }
    }
    pub(crate) fn line(self) -> &'static str {
        match self {
            Step::Welcome => "Agents for research, errands, bots and code, on your own machines.",
            Step::Account => "Your agents run on it. You can add more later.",
            Step::Machine => "Agents work on computers you own.",
            Step::Projects => "Folders agents can work in. You can skip this.",
            Step::Keys => "Found on this machine. Agents use them by name and never see them.",
            Step::Model => "New chats start with it. You can switch in any chat.",
            Step::Access => "What agents can touch. You can change it per chat.",
            Step::Ready => "Change anything now, or later in Settings.",
        }
    }
}

/// An account tile: a subscription signs in in the browser, the rest take a key.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Tile {
    pub(crate) provider: &'static str,
    /// The connection method; empty is the company's default.
    pub(crate) method: &'static str,
    pub(crate) name: &'static str,
    pub(crate) line: &'static str,
    pub(crate) key: bool,
}

/// The account tiles, as the mock names them.
pub(crate) const TILES: [Tile; 6] = [
    Tile {
        provider: "claude",
        method: "claude_code",
        name: "Claude Subscription",
        line: "Use your Claude plan",
        key: false,
    },
    Tile {
        provider: "openai",
        method: "codex_signin",
        name: "OpenAI Codex",
        line: "Use your ChatGPT plan",
        key: false,
    },
    Tile {
        provider: "github_copilot",
        method: "signin",
        name: "GitHub Copilot",
        line: "Use your Copilot plan",
        key: false,
    },
    Tile {
        provider: "google",
        method: "gemini_signin",
        name: "Gemini CLI Subscription",
        line: "Use your Google account",
        key: false,
    },
    Tile {
        provider: "openrouter",
        method: "",
        name: "OpenRouter",
        line: "Paste an API key",
        key: true,
    },
    Tile {
        provider: "claude",
        method: "api_key",
        name: "Anthropic",
        line: "Paste an API key",
        key: true,
    },
];

impl Tile {
    /// Whether a saved account is this tile's: the same company, signed in the
    /// same way (a subscription, or a key).
    pub(crate) fn owns(&self, provider: &str, method: &str) -> bool {
        use kanto_frontend_shared::presentation::connection_methods::{
            find_method, method_kind, MethodKind,
        };
        provider == self.provider
            && find_method(provider, method)
                .is_some_and(|found| (method_kind(found) == MethodKind::Key) == self.key)
    }
}

/// One plain line under a model's name; anything not listed shows its company.
pub(crate) fn model_line(label: &str) -> Option<&'static str> {
    match label {
        "Claude Opus 5.5" => Some("Most capable, for hard work"),
        "Claude Sonnet 5.5" => Some("Fast, for everyday work"),
        "Claude Fable 5.1" => Some("Careful, for long tasks"),
        "Claude Haiku 5.5" => Some("Fastest, for small tasks"),
        _ => None,
    }
}

/// The pairing QR: the machine's one-time ticket, which a phone scans. Dark
/// modules as one path in a square of `size` modules.
pub(crate) fn qr_path(ticket: &str) -> Option<(i32, String)> {
    let code = qrcodegen::QrCode::encode_text(ticket, qrcodegen::QrCodeEcc::Medium).ok()?;
    let size = code.size();
    let mut path = String::new();
    for y in 0..size {
        for x in 0..size {
            if code.get_module(x, y) {
                path.push_str(&format!("M{x} {y}h1v1h-1z"));
            }
        }
    }
    Some((size, path))
}

pub(crate) const ACCESS: [(AccessScope, &str, &str, &str); 4] = [
    (
        AccessScope::ReadOnly,
        "Read only",
        "Reads the project and answers. Changes nothing.",
        "eye",
    ),
    (
        AccessScope::WorkspaceWrite,
        "Workspace write",
        "Edits and runs commands inside the project. Can’t touch anything outside it.",
        "edit",
    ),
    (
        AccessScope::AutoReview,
        "Auto-review",
        "Runs without a sandbox. A reviewer agent blocks risky commands.",
        "shield-check",
    ),
    (
        AccessScope::FullAccess,
        "Full access",
        "Anything on this machine. No sandbox.",
        "bolt",
    ),
];

/// A folder picked to become a project at Start chatting.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Folder {
    pub(crate) title: String,
    pub(crate) path: String,
}

/// A typed folder path as a project: named after its last part. `None` when
/// the path is empty or too long for the machine.
pub(crate) fn folder(path: &str) -> Option<Folder> {
    let path = path.trim();
    if path.is_empty() || path.len() > 4096 {
        return None;
    }
    let name = path
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path);
    let mut title = name.to_owned();
    while title.len() > 256 {
        title.pop();
    }
    Some(Folder {
        title,
        path: path.to_owned(),
    })
}

/// What a suggested folder's row says under its name: "Git · changed today",
/// "Changed last week", or just "Git" when its time is unknown.
pub(crate) fn folder_line(
    git: bool,
    modified_at: Option<i64>,
    now: i64,
    offset_minutes: i32,
) -> String {
    use crate::features::attention::needs::day_start;
    let when = modified_at.map(|at| {
        match (day_start(now, offset_minutes) - day_start(at, offset_minutes)).div_euclid(86_400) {
            ..=0 => "changed today".to_owned(),
            1 => "changed yesterday".to_owned(),
            2..=6 => "changed this week".to_owned(),
            7..=13 => "changed last week".to_owned(),
            _ => format!(
                "changed {}",
                crate::features::formatting::month_day(at, offset_minutes)
            ),
        }
    });
    match (git, when) {
        (true, Some(when)) => format!("Git · {when}"),
        (true, None) => "Git".to_owned(),
        (false, Some(when)) => {
            let mut chars = when.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        }
        (false, None) => String::new(),
    }
}

/// The suggested folder a dropped folder is, by its name. A browser hands over
/// only the name, so a folder that wasn't suggested needs its path typed.
pub(crate) fn dropped<'a>(
    name: &str,
    suggested: &'a [SuggestedProjectFolder],
) -> Option<&'a SuggestedProjectFolder> {
    let name = name.trim();
    (!name.is_empty())
        .then(|| suggested.iter().find(|folder| folder.name == name))
        .flatten()
}

/// Pairing another machine: the short code it types, and the QR a phone scans.
#[derive(Clone, Copy, PartialEq)]
struct Pairing {
    code: Signal<Option<PairingTicket>>,
    /// The machine's one-time ticket behind the QR. None shows the code alone.
    qr: Signal<Option<String>>,
    busy: Signal<bool>,
    failed: Signal<bool>,
}

/// Asks this machine for a short pairing code (eight characters, typed into
/// Kanto on the other machine, for ten minutes) and a ticket for the QR.
fn pair_code(app: Signal<AppState>, pairing: Pairing) {
    let Pairing {
        mut code,
        mut qr,
        mut busy,
        mut failed,
    } = pairing;
    if *busy.peek() {
        return;
    }
    let source = crate::features::run_view::capture(app);
    busy.set(true);
    failed.set(false);
    code.set(None);
    qr.set(None);
    spawn(async move {
        let result = async {
            source.revalidate_runtime().await?;
            let endpoint = source.endpoint()?;
            // The machine enforces its own expiry. Start the local countdown
            // before sending so network delay can't extend it.
            let until =
                crate::platform::frame::now() + SETUP_PAIRING_CODE_TTL_SECONDS as f64 * 1_000.0;
            let short = endpoint.create_setup_pairing_code().await?;
            // A phone pairs from the ticket; without one the code still works.
            let ticket = endpoint
                .create_pairing_offer()
                .await
                .ok()
                .map(|offer| offer.ticket);
            source.revalidate_runtime().await?;
            Ok::<_, ClientError>((short.code, ticket, until))
        }
        .await;
        busy.set(false);
        if !source.runtime_current() {
            return;
        }
        match result {
            Ok((ticket, scan, copy_until_ms)) => {
                qr.set(scan);
                code.set(Some(PairingTicket {
                    source,
                    ticket,
                    copy_until_ms,
                }));
            }
            Err(_) => {
                failed.set(true);
                crate::features::notice::show(app, "Couldn't make a pairing code.");
            }
        }
    });
}

/// The keys setup saves as this machine's secrets: the ticked ones, by the
/// name the machine suggests. Paths only; key contents never reach the app.
pub(crate) fn key_selection(found: &[SshKeyCandidate], ticked: &[String]) -> Vec<SshKeySelection> {
    found
        .iter()
        .filter(|key| ticked.contains(&key.path))
        .map(|key| SshKeySelection {
            path: key.path.clone(),
            name: key.suggested_name.clone(),
        })
        .collect()
}

/// A model you can pick: its provider, id and name.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ModelChoice {
    pub(crate) provider: String,
    pub(crate) id: String,
    pub(crate) label: String,
}

pub(crate) fn models(state: &AppState) -> Vec<ModelChoice> {
    state
        .model_catalogs()
        .into_iter()
        .flat_map(|(provider, models)| {
            models.into_iter().map(move |model| ModelChoice {
                provider: provider.clone(),
                id: model.id,
                label: model.label,
            })
        })
        .collect()
}

/// The model setup saves: the one you picked, else the saved default, else the first.
pub(crate) fn chosen(
    models: &[ModelChoice],
    picked: Option<&(String, String)>,
    saved: &DefaultRuntimeSelection,
) -> Option<ModelChoice> {
    let find = |provider: &str, id: &str| {
        models
            .iter()
            .find(|model| model.provider == provider && model.id == id)
            .cloned()
    };
    picked
        .and_then(|(provider, id)| find(provider, id))
        .or_else(|| find(&saved.provider_id, &saved.model_id))
        .or_else(|| models.first().cloned())
}

/// The efforts a model offers, never empty while it has levels.
pub(crate) fn efforts(state: &AppState, model: &ModelChoice) -> Vec<ThinkingVariant> {
    crate::features::provider_catalog::state::thinking_options_for_model(
        state,
        &model.provider,
        &model.id,
    )
    .into_iter()
    .map(|option| option.variant)
    .filter(|variant| *variant != ThinkingVariant::Default)
    .collect()
}

/// The chosen effort if this model offers it, else Medium, else its first.
pub(crate) fn effort(
    levels: &[ThinkingVariant],
    chosen: Option<ThinkingVariant>,
) -> Option<ThinkingVariant> {
    chosen
        .filter(|level| levels.contains(level))
        .or_else(|| {
            levels
                .iter()
                .copied()
                .find(|level| level.label() == "Medium")
        })
        .or_else(|| levels.first().copied())
}

fn logo(id: &str) -> &'static str {
    find_provider(id).map_or(
        kanto_contracts::providers::metadata::UNKNOWN_PROVIDER_LOGO_SVG,
        |provider| provider.logo_svg,
    )
}

fn provider_label(id: &str) -> String {
    find_provider(id).map_or_else(|| id.to_owned(), |provider| provider.label.to_owned())
}

#[component]
fn Check() -> Element {
    rsx! { span { class: "sc-check", aria_hidden: "true", SkIcon { name: "check", size: 14 } } }
}

#[component]
fn Progress(index: usize) -> Element {
    rsx! {
        div { class: "sc-progress", role: "progressbar", aria_label: "Setup progress",
            "aria-valuemin": "1", "aria-valuemax": "{STEPS.len()}", "aria-valuenow": "{index + 1}",
            for (at, _) in STEPS.iter().enumerate() {
                i { key: "{at}", class: if at < index { "done" } else if at == index { "current" } else { "" } }
            }
        }
    }
}

#[component]
fn Flow(app: Signal<AppState>, setup: Setup) -> Element {
    let phone = !crate::routes::use_wide_layout();
    let mut step = use_signal(|| Step::Welcome);
    // 1 going forward, -1 going back: the step slides in from that side.
    let mut forward = use_signal(|| true);
    let signed_in = use_callback(|_: ()| {});
    let connect = crate::features::provider_settings::use_connect(app, signed_in);
    // The key tile open for typing, and the key typed into it.
    let typing = use_signal(|| None::<&'static str>);
    let typed = use_signal(String::new);
    // Enter continues while the page itself has focus, not a control on it.
    let mut on_page = use_signal(|| false);
    let mut pair_open = use_signal(|| false);
    let pairing = Pairing {
        code: use_signal(|| None::<PairingTicket>),
        qr: use_signal(|| None::<String>),
        busy: use_signal(|| false),
        failed: use_signal(|| false),
    };
    let expired = use_pairing_expiry(pairing.code);
    let mut devices = use_signal(|| None::<Vec<PairedDevice>>);
    let mut status = use_signal(|| None::<SetupState>);
    let mut picked = use_signal(Vec::<Folder>::new);
    let mut path = use_signal(String::new);
    let mut suggested = use_signal(|| None::<Vec<SuggestedProjectFolder>>);
    let mut dragging = use_signal(|| false);
    let mut model = use_signal(|| None::<(String, String)>);
    let mut chosen_effort = use_signal(|| None::<ThinkingVariant>);
    let mut all_models = use_signal(|| false);
    let mut keys = use_signal(|| None::<Vec<SshKeyCandidate>>);
    let mut ticked = use_signal(Vec::<String>::new);
    let mut access = use_signal(|| {
        crate::features::settings::general_preferences::default_access()
            .unwrap_or(AccessScope::WorkspaceWrite)
    });
    let busy = use_signal(|| false);

    // The machine step lists the devices paired with this machine, read when it opens.
    use_effect(move || {
        if step() != Step::Machine || devices.peek().is_some() {
            return;
        }
        let source = crate::features::run_view::capture(app);
        source.clone().spawn(async move {
            let result = async {
                source.revalidate_runtime().await?;
                let endpoint = source.endpoint()?;
                let devices = endpoint.paired_devices().await?;
                Ok::<_, ClientError>((devices, endpoint.setup_status().await.ok()))
            }
            .await;
            if source.runtime_current() {
                let (found, machine) = result.unwrap_or_default();
                devices.set(Some(found));
                status.set(machine);
            }
        });
    });

    // The projects step suggests folders on this machine, read when it opens.
    // A failed read suggests nothing; the path can still be typed.
    use_effect(move || {
        if step() != Step::Projects || suggested.peek().is_some() {
            return;
        }
        let source = crate::features::run_view::capture(app);
        source.clone().spawn(async move {
            let result = async {
                source.revalidate_runtime().await?;
                source.endpoint()?.suggest_project_folders().await
            }
            .await;
            if source.runtime_current() {
                suggested.set(Some(result.unwrap_or_default()));
            }
        });
    });

    // The keys step lists the SSH keys this machine finds, read when it opens.
    // Every key starts ticked. A failed read lists none; nothing is lost.
    use_effect(move || {
        if step() != Step::Keys || keys.peek().is_some() {
            return;
        }
        let source = crate::features::run_view::capture(app);
        source.clone().spawn(async move {
            let result = async {
                source.revalidate_runtime().await?;
                source.endpoint()?.list_ssh_keys().await
            }
            .await;
            if source.runtime_current() {
                let found = result.unwrap_or_default();
                ticked.set(found.iter().map(|key| key.path.clone()).collect());
                keys.set(Some(found));
            }
        });
    });

    let current = step();
    let state = app.read();
    let accounts: Vec<_> = state
        .auth
        .accounts
        .iter()
        .filter(|account| account.usable())
        .cloned()
        .collect();
    let others: Vec<_> = accounts
        .iter()
        .filter(|account| {
            !TILES
                .iter()
                .any(|tile| tile.owns(&account.provider_id, &account.method))
        })
        .cloned()
        .collect();
    let served = status.read().clone();
    let machine = Some(state.machine_name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .or_else(|| {
            served
                .as_ref()
                .map(|s| s.machine_name.trim().to_owned())
                .filter(|name| !name.is_empty())
        })
        .unwrap_or_else(|| "This machine".to_owned());
    let machine_os = served
        .as_ref()
        .and_then(|s| os_label(&s.machine_os))
        .unwrap_or_else(|| "This machine".to_owned());
    let paired: Vec<_> = devices()
        .unwrap_or_default()
        .into_iter()
        .filter(|device| device.enabled)
        .collect();
    let projects = state.projects.items.clone();
    let choices = models(&state);
    let saved = crate::features::settings::defaults::empty_runtime_selection(&state);
    let picked_model = model();
    let pick = chosen(&choices, picked_model.as_ref(), &saved);
    let levels = pick
        .as_ref()
        .map(|choice| efforts(&state, choice))
        .unwrap_or_default();
    let saved_effort =
        (saved.thinking_variant != ThinkingVariant::Default).then_some(saved.thinking_variant);
    let level = effort(&levels, chosen_effort().or(saved_effort));
    drop(state);
    let shown: Vec<_> = if all_models() {
        choices.clone()
    } else {
        choices.iter().take(6).cloned().collect()
    };
    let can_continue = current != Step::Account || !accounts.is_empty();
    let found_keys = keys().unwrap_or_default();
    let ticked_now = ticked();
    let primary = match current {
        Step::Ready => "Start chatting",
        Step::Projects if picked.read().is_empty() && projects.is_empty() => "Skip for now",
        Step::Keys if key_selection(&found_keys, &ticked_now).is_empty() => "Skip for now",
        _ => "Continue",
    };
    let index = current.index().unwrap_or(0);
    let welcome = current == Step::Welcome;
    let col_class = if forward() {
        "sc-col forward"
    } else {
        "sc-col back"
    };
    let root_class = match (phone, welcome) {
        (true, true) => "sc phone welcome",
        (true, false) => "sc phone",
        (false, true) => "sc welcome",
        (false, false) => "sc",
    };
    let minutes = (SETUP_PAIRING_CODE_TTL_SECONDS + 59) / 60;
    let now = crate::platform::clock::now_seconds();
    let suggestions: Vec<_> = suggested().unwrap_or_default();
    let suggested_paths: Vec<String> = suggestions
        .iter()
        .map(|folder| folder.path.clone())
        .collect();
    let access_now = access();
    let access_label = ACCESS
        .iter()
        .find(|row| row.0 == access_now)
        .map_or("", |row| row.1);
    let summary = [
        (
            Step::Account,
            "plug",
            "Model account",
            if accounts.is_empty() {
                "None yet".to_owned()
            } else {
                accounts
                    .iter()
                    .map(|account| {
                        format!(
                            "{} · {}",
                            provider_label(&account.provider_id),
                            account
                                .detail
                                .clone()
                                .unwrap_or_else(|| account.label.clone())
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        ),
        (
            Step::Machine,
            "laptop",
            "Machines",
            std::iter::once(machine.clone())
                .chain(paired.iter().map(|device| device.name.clone()))
                .collect::<Vec<_>>()
                .join(", "),
        ),
        (Step::Projects, "folder", "Projects", {
            let names: Vec<_> = projects
                .iter()
                .map(|project| project.title.clone())
                .chain(picked.read().iter().map(|folder| folder.title.clone()))
                .collect();
            if names.is_empty() {
                "None yet".to_owned()
            } else {
                names.join(", ")
            }
        }),
        (Step::Keys, "key", "SSH keys", {
            let names: Vec<_> = key_selection(&found_keys, &ticked_now)
                .into_iter()
                .map(|key| key.name)
                .collect();
            if names.is_empty() {
                "None".to_owned()
            } else {
                names.join(", ")
            }
        }),
        (
            Step::Model,
            "brain",
            "Model",
            match (&pick, level) {
                (Some(choice), Some(level)) => {
                    format!("{} · {} effort", choice.label, level.label())
                }
                (Some(choice), None) => choice.label.clone(),
                (None, _) => "None yet".to_owned(),
            },
        ),
        (
            Step::Access,
            ACCESS
                .iter()
                .find(|row| row.0 == access_now)
                .map_or("shield", |row| row.3),
            "Access",
            access_label.to_owned(),
        ),
    ];
    let mut go = move |to: Step| {
        let from = step.peek().index();
        forward.set(to.index() >= from);
        step.set(to);
    };
    let save = {
        let pick = pick.clone();
        let chosen_keys = key_selection(&found_keys, &ticked_now);
        move || {
            let defaults = pick.clone().map(|choice| {
                let mut selection = saved.clone();
                selection.provider_id = choice.provider;
                selection.model_id = choice.id;
                selection.model_selection = None;
                selection.thinking_variant = level.unwrap_or(ThinkingVariant::Default);
                selection
            });
            finish(
                app,
                setup,
                picked,
                chosen_keys.clone(),
                defaults,
                access_now,
                busy,
            );
        }
    };
    let mut next = {
        move || {
            if !can_continue || busy() {
                return;
            }
            if current == Step::Ready {
                save();
            } else {
                go(current.next());
            }
        }
    };
    let mut enter = next.clone();
    let add_path = move || {
        let Some(folder) = folder(&path.peek()) else {
            return;
        };
        let taken = picked.peek().iter().any(|item| item.path == folder.path)
            || app
                .peek()
                .projects
                .items
                .iter()
                .any(|project| project.location.as_deref() == Some(folder.path.as_str()));
        if !taken {
            picked.write().push(folder);
        }
        path.set(String::new());
    };

    rsx! {
        style { dangerous_inner_html: STYLE }
        div { class: root_class, role: "main", aria_label: "Setup", tabindex: "-1",
            onmounted: move |event: MountedEvent| { spawn(async move { let _ = event.data().set_focus(true).await; }); },
            onfocus: move |_| on_page.set(true),
            onfocusout: move |_| on_page.set(false),
            onkeydown: move |event: KeyboardEvent| {
                if event.key() == Key::Enter && !event.is_composing() && !event.modifiers().shift() && *on_page.peek() {
                    event.prevent_default();
                    enter();
                }
            },
            if welcome { div { class: "sc-glow", aria_hidden: "true" } }
            header { class: "sc-top",
                if phone && !welcome {
                    Button { r#type: "button", class: "sc-icon-button sc-back-icon", aria_label: "Back", title: "Back",
                        onclick: move |_| go(current.back()), SkIcon { name: "back", size: 20 } }
                    Progress { index }
                } else {
                    span { class: "sc-brand", span { class: "grid size-[22px] place-items-center [&_svg]:size-[22px]", crate::components::shared::icons::KantoMark {} } span { "Kanto" } }
                }
                Button { r#type: "button", class: "sc-skip", onclick: move |_| skip(app, setup), "Skip setup" }
            }
            if !welcome && !phone { div { class: "sc-progress-row", Progress { index } } }

            div { class: "sc-main",
                div { key: "{current:?}", class: col_class,
                    if welcome {
                        div { class: "sc-welcome",
                            span { class: "sc-mark", span { class: "grid place-items-center [&_svg]:size-16", crate::components::shared::icons::KantoMark {} } }
                            h1 { {current.title()} }
                            p { class: "sc-line", {current.line()} }
                            Button { r#type: "button", class: "sc-primary sc-start", onclick: move |_| go(current.next()), "Get started" }
                        }
                    } else {
                        div { class: "sc-head", h1 { {current.title()} } p { class: "sc-line", {current.line()} } }
                        match current {
                            Step::Account => rsx! {
                                div { class: "sc-grid",
                                    for account in others.clone() {
                                        div { key: "{account.provider_id}/{account.id}", class: "sc-card sc-provider selected",
                                            Button { r#type: "button", class: "sc-card-main", aria_pressed: "true", disabled: true,
                                                span { class: "sc-logo", crate::features::provider_settings::ProviderLogo { logo_svg: logo(&account.provider_id) } }
                                                span { class: "sc-text", strong { {provider_label(&account.provider_id)} } span { {account.detail.clone().unwrap_or_else(|| account.label.clone())} } }
                                                Check {}
                                            }
                                        }
                                    }
                                    for tile in TILES {
                                        AccountTile { key: "{tile.name}", tile, account: accounts.iter().find(|account| tile.owns(&account.provider_id, &account.method)).cloned(), connect, typing, typed }
                                    }
                                }
                            },
                            Step::Machine => rsx! {
                                div { class: "sc-stack",
                                    div { class: "sc-card selected sc-machine",
                                        span { class: "sc-logo big", SkIcon { name: "laptop", size: 26 } }
                                        span { class: "sc-text", strong { "{machine}" } span { "{machine_os}" } }
                                        Check {}
                                    }
                                    for device in paired.clone() {
                                        div { key: "{device.id}", class: "sc-card selected sc-machine",
                                            span { class: "sc-logo big", SkIcon { name: "monitor", size: 24 } }
                                            span { class: "sc-text", strong { "{device.name}" } span { {paired_line(device.paired_at, now)} } }
                                            Check {}
                                        }
                                    }
                                    div { class: if pair_open() { "sc-card sc-pair active" } else { "sc-card sc-pair" },
                                        Button { r#type: "button", class: "sc-card-main", aria_expanded: "{pair_open()}",
                                            onclick: move |_| {
                                                let opening = !pair_open();
                                                pair_open.set(opening);
                                                if opening && pairing.code.peek().is_none() && !*pairing.busy.peek() {
                                                    pair_code(app, pairing);
                                                }
                                            },
                                            span { class: "sc-logo big quiet", SkIcon { name: "plus", size: 22 } }
                                            span { class: "sc-text", strong { "Pair another machine" } span { "A laptop, a server or a phone" } }
                                            span { class: "sc-chevron", SkIcon { name: "chevron", size: 18 } }
                                        }
                                        if pair_open() {
                                            PairBody { app, pairing, expired, minutes }
                                        }
                                    }
                                }
                            },
                            Step::Projects => rsx! {
                                div { class: "sc-stack",
                                    // A browser can't hand over a folder's path: a dropped folder is matched to
                                    // a suggestion by name, and Choose a folder goes to the path below.
                                    label { class: if dragging() { "sc-drop dragging" } else { "sc-drop" }, r#for: "sc-folder-path",
                                        ondragover: move |event: DragEvent| { event.prevent_default(); dragging.set(true); },
                                        ondragleave: move |_| dragging.set(false),
                                        ondrop: {
                                            let suggestions = suggestions.clone();
                                            move |event: DragEvent| {
                                                event.prevent_default();
                                                dragging.set(false);
                                                let name = event.files().into_iter().next().map(|file| file.name()).unwrap_or_default();
                                                match dropped(&name, &suggestions) {
                                                    Some(found) => {
                                                        if !picked.peek().iter().any(|item| item.path == found.path) {
                                                            picked.write().push(Folder { title: found.name.clone(), path: found.path.clone() });
                                                        }
                                                    }
                                                    None if !name.trim().is_empty() => crate::features::notice::show(app, "Type that folder’s path below to add it."),
                                                    None => {}
                                                }
                                            }
                                        },
                                        span { class: "sc-drop-icon", SkIcon { name: "folder-open", size: 26 } }
                                        strong { "Choose a folder" }
                                        span { "or drop one here" }
                                    }
                                    if !suggestions.is_empty() {
                                        div { class: "sc-rows", role: "group", aria_label: "Folders on this machine",
                                            for found in suggestions.clone() {
                                                Button { key: "suggested-{found.path}", r#type: "button",
                                                    class: if picked.read().iter().any(|item| item.path == found.path) { "sc-card sc-row selected" } else { "sc-card sc-row" },
                                                    aria_pressed: "{picked.read().iter().any(|item| item.path == found.path)}",
                                                    onclick: {
                                                        let found = found.clone();
                                                        move |_| {
                                                            let on = picked.peek().iter().any(|item| item.path == found.path);
                                                            if on {
                                                                picked.write().retain(|item| item.path != found.path);
                                                            } else {
                                                                picked.write().push(Folder { title: found.name.clone(), path: found.path.clone() });
                                                            }
                                                        }
                                                    },
                                                    span { class: "sc-logo", SkIcon { name: "folder", size: 20 } }
                                                    span { class: "sc-text", strong { "{found.name}" }
                                                        span { {
                                                            let line = folder_line(found.git, found.modified_at, now, crate::platform::clock::utc_offset_minutes(now));
                                                            if line.is_empty() { found.path.clone() } else { format!("{} · {line}", found.path) }
                                                        } }
                                                    }
                                                    span { class: if picked.read().iter().any(|item| item.path == found.path) { "sc-box on" } else { "sc-box" }, aria_hidden: "true",
                                                        if picked.read().iter().any(|item| item.path == found.path) { SkIcon { name: "check", size: 14 } }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    label { class: "sc-path",
                                        span { class: "sc-label", "Folder path" }
                                        div { class: "sc-path-row",
                                            Input { id: "sc-folder-path", class: "sc-input", value: path(), placeholder: "/home/you/project", autocomplete: "off", spellcheck: "false",
                                                oninput: move |event: FormEvent| path.set(event.value()),
                                                onkeydown: {
                                                    let mut add_path = add_path;
                                                    move |event: KeyboardEvent| if event.key() == Key::Enter {
                                                        event.prevent_default();
                                                        add_path();
                                                    }
                                                } }
                                            Button { r#type: "button", class: "sc-primary sc-small", disabled: folder(&path()).is_none(),
                                                onclick: { let mut add_path = add_path; move |_| add_path() }, "Add" }
                                        }
                                    }
                                    div { class: "sc-rows", role: "group", aria_label: "Projects",
                                        for project in projects.clone() {
                                            div { key: "saved-{project.id}", class: "sc-card sc-row selected",
                                                span { class: "sc-logo", SkIcon { name: "folder", size: 20 } }
                                                span { class: "sc-text", strong { "{project.title}" } span { {project.location.clone().unwrap_or_else(|| "Already a project".to_owned())} } }
                                                Check {}
                                            }
                                        }
                                        for item in picked().into_iter().filter(|item| !suggested_paths.contains(&item.path)) {
                                            Button { key: "{item.path}", r#type: "button", class: "sc-card sc-row selected", aria_pressed: "true",
                                                aria_label: "Remove {item.title}",
                                                onclick: { let path = item.path.clone(); move |_| picked.write().retain(|folder| folder.path != path) },
                                                span { class: "sc-logo", SkIcon { name: "folder", size: 20 } }
                                                span { class: "sc-text", strong { "{item.title}" } span { "{item.path}" } }
                                                span { class: "sc-box on", aria_hidden: "true", SkIcon { name: "check", size: 14 } }
                                            }
                                        }
                                    }
                                }
                            },
                            Step::Keys => rsx! {
                                match keys() {
                                    None => rsx! { span { class: "sc-spin", role: "status", aria_label: "Looking for keys", SkIcon { name: "loader", size: 18 } } },
                                    Some(found) if found.is_empty() => rsx! { p { class: "sc-empty", "No SSH keys on this machine." } },
                                    Some(found) => rsx! {
                                        div { class: "sc-rows", role: "group", aria_label: "SSH keys on this machine",
                                            for key in found {
                                                Button { key: "{key.path}", r#type: "button",
                                                    class: if ticked_now.contains(&key.path) { "sc-card sc-row selected" } else { "sc-card sc-row" },
                                                    aria_pressed: "{ticked_now.contains(&key.path)}",
                                                    onclick: {
                                                        let path = key.path.clone();
                                                        move |_| {
                                                            let on = ticked.peek().contains(&path);
                                                            if on {
                                                                ticked.write().retain(|item| *item != path);
                                                            } else {
                                                                ticked.write().push(path.clone());
                                                            }
                                                        }
                                                    },
                                                    span { class: "sc-logo", SkIcon { name: "key", size: 20 } }
                                                    span { class: "sc-text", strong { "{key.suggested_name}" } span { "{key.path}" } }
                                                    span { class: if ticked_now.contains(&key.path) { "sc-box on" } else { "sc-box" }, aria_hidden: "true",
                                                        if ticked_now.contains(&key.path) { SkIcon { name: "check", size: 14 } }
                                                    }
                                                }
                                            }
                                        }
                                    },
                                }
                            },
                            Step::Model => rsx! {
                                if choices.is_empty() {
                                    p { class: "sc-empty", "Connect a model account to choose a model." }
                                } else {
                                    div { class: "sc-grid two", role: "radiogroup", aria_label: "Model",
                                        for option in shown.clone() {
                                            Button { key: "{option.provider}/{option.id}", r#type: "button", role: "radio",
                                                class: if pick.as_ref() == Some(&option) { "sc-card sc-model selected" } else { "sc-card sc-model" },
                                                aria_checked: "{pick.as_ref() == Some(&option)}",
                                                onclick: { let option = option.clone(); move |_| model.set(Some((option.provider.clone(), option.id.clone()))) },
                                                span { class: "sc-logo", crate::features::provider_settings::ProviderLogo { logo_svg: logo(&option.provider) } }
                                                span { class: "sc-text", strong { "{option.label}" } span { {model_line(&option.label).map_or_else(|| provider_label(&option.provider), str::to_owned)} } }
                                                if pick.as_ref() == Some(&option) { Check {} }
                                            }
                                        }
                                    }
                                    if choices.len() > 6 {
                                        Button { r#type: "button", class: "sc-text-button", onclick: move |_| all_models.toggle(),
                                            if all_models() { "Show fewer" } else { "Show all {choices.len()} models" } }
                                    }
                                    if !levels.is_empty() {
                                        div { class: "sc-section",
                                            span { class: "sc-label", "Effort" }
                                            div { class: "sc-seg", role: "radiogroup", aria_label: "Effort",
                                                for option in levels.clone() {
                                                    Button { key: "{option.label()}", r#type: "button", role: "radio", aria_checked: "{level == Some(option)}",
                                                        class: if level == Some(option) { "on" } else { "" },
                                                        onclick: move |_| chosen_effort.set(Some(option)), {option.label()} }
                                                }
                                            }
                                        }
                                    }
                                }
                            },
                            Step::Access => rsx! {
                                div { class: "sc-stack", role: "radiogroup", aria_label: "Access",
                                    for (scope, label, description, icon) in ACCESS {
                                        Button { key: "{label}", r#type: "button", role: "radio", aria_checked: "{access_now == scope}",
                                            class: if access_now == scope { "sc-card sc-row sc-access selected" } else { "sc-card sc-row sc-access" },
                                            onclick: move |_| access.set(scope),
                                            span { class: "sc-logo", SkIcon { name: icon, size: 20 } }
                                            span { class: "sc-text", strong { {label} } span { {description} } }
                                            span { class: if access_now == scope { "sc-radio on" } else { "sc-radio" }, aria_hidden: "true" }
                                        }
                                    }
                                }
                            },
                            _ => rsx! {
                                div { class: "sc-summary",
                                    for (to, icon, label, value) in summary.clone() {
                                        div { key: "{label}", class: "sc-summary-row",
                                            span { class: "sc-logo", SkIcon { name: icon, size: 20 } }
                                            span { class: "sc-text", span { class: "sc-summary-label", {label} } strong { "{value}" } }
                                            Button { r#type: "button", class: "sc-text-button", aria_label: "Change {label}", onclick: move |_| go(to), "Change" }
                                        }
                                    }
                                }
                            },
                        }
                    }
                }
            }

            if !welcome {
                footer { class: "sc-foot",
                    div { class: "sc-foot-in",
                        if !phone { Button { r#type: "button", class: "sc-text-button sc-back", onclick: move |_| go(current.back()), "Back" } }
                        span { class: "sc-grow" }
                        Button { r#type: "button", class: "sc-primary", disabled: !can_continue || busy(), onclick: move |_| next(), "{primary}" }
                    }
                }
            }
        }
    }
}

#[component]
fn AccountTile(
    tile: Tile,
    account: Option<crate::features::provider_catalog::state::ProviderAccount>,
    connect: crate::features::provider_settings::Connect,
    typing: Signal<Option<&'static str>>,
    typed: Signal<String>,
) -> Element {
    let mut typing = typing;
    let mut typed = typed;
    let connected = account.is_some();
    let signing = !tile.key && connect.connecting(tile.provider, tile.method);
    let keying = tile.key && !connected && typing() == Some(tile.name);
    let shown = match &account {
        Some(account) => account
            .detail
            .clone()
            .unwrap_or_else(|| account.label.clone()),
        None if signing => "Finish in your browser".to_owned(),
        None => tile.line.to_owned(),
    };
    let class = match (connected, signing || keying) {
        (true, _) => "sc-card sc-provider selected",
        (false, true) => "sc-card sc-provider active",
        (false, false) => "sc-card sc-provider",
    };
    let submit = move || {
        let key = typed.peek().trim().to_owned();
        if key.is_empty() {
            return;
        }
        connect.key(
            tile.provider.to_owned(),
            tile.method.to_owned(),
            tile.name.to_owned(),
            key,
        );
        typed.set(String::new());
        typing.set(None);
    };
    rsx! {
        div { class,
            Button { r#type: "button", class: "sc-card-main", aria_pressed: "{connected}", disabled: connected,
                onclick: move |_| {
                    if signing {
                        connect.cancel();
                    } else if keying {
                        typing.set(None);
                    } else if tile.key {
                        typed.set(String::new());
                        typing.set(Some(tile.name));
                    } else {
                        connect.browser(tile.provider.to_owned(), tile.method.to_owned(), None);
                    }
                },
                span { class: "sc-logo", crate::features::provider_settings::ProviderLogo { logo_svg: logo(tile.provider) } }
                span { class: "sc-text", strong { {tile.name} } span { "{shown}" } }
                if connected {
                    Check {}
                } else if signing {
                    span { class: "sc-spin", role: "status", aria_label: "Waiting for sign-in", SkIcon { name: "loader", size: 18 } }
                }
            }
            if keying {
                Form { class: "sc-key",
                    onsubmit: { let mut submit = submit; move |event: FormEvent| { event.prevent_default(); submit(); } },
                    Input { class: "sc-input", r#type: "password", autocomplete: "off", autofocus: true, aria_label: "{tile.name} API key",
                        placeholder: "Paste your API key", value: typed(), oninput: move |event: FormEvent| typed.set(event.value()) }
                    Button { r#type: "submit", class: "sc-primary sc-small", disabled: typed().trim().is_empty() || connect.busy(), "Connect" }
                }
            }
            if signing {
                if let Some(attempt) = connect.attempt() {
                    div { class: "sc-sign-in", crate::features::provider_settings::SettingsOAuthStatus { attempt, on_forwarded: move |_| {} } }
                }
            }
        }
    }
}

/// Pairing another machine: a phone scans the QR, a computer types the code.
#[component]
fn PairBody(app: Signal<AppState>, pairing: Pairing, expired: bool, minutes: i64) -> Element {
    let offer = (pairing.code)().filter(|offer| offer.source.runtime_current());
    let qr = (pairing.qr)().as_deref().and_then(qr_path);
    rsx! {
        div { class: "sc-pair-body",
            match (offer, (pairing.failed)()) {
                (Some(offer), _) if !expired => rsx! {
                    if let Some((size, path)) = qr {
                        svg { class: "sc-qr", view_box: "-2 -2 {size + 4} {size + 4}", role: "img", "aria-label": "Pairing QR code",
                            rect { x: "-2", y: "-2", width: "{size + 4}", height: "{size + 4}", rx: "2", fill: "#fff" }
                            path { d: "{path}", fill: "#111" }
                        }
                    }
                    div { class: "sc-pair-text",
                        span { class: "sc-label", "Pairing code" }
                        strong { class: "sc-code", "{offer.ticket}" }
                        span { "Install Kanto on the other machine, open it and scan this, or type the code. It works for {minutes} minutes." }
                    }
                },
                (Some(_), _) => rsx! {
                    div { class: "sc-pair-text",
                        span { "This code expired." }
                        div { class: "sc-pair-actions",
                            Button { r#type: "button", class: "sc-text-button", disabled: (pairing.busy)(),
                                onclick: move |_| pair_code(app, pairing), "New code" }
                        }
                    }
                },
                (None, true) => rsx! {
                    div { class: "sc-pair-actions",
                        Button { r#type: "button", class: "sc-text-button", disabled: (pairing.busy)(),
                            onclick: move |_| pair_code(app, pairing), "Try again" }
                    }
                },
                (None, false) => rsx! {
                    span { class: "sc-spin", role: "status", aria_label: "Making a code", SkIcon { name: "loader", size: 18 } }
                },
            }
        }
    }
}

/// Skip setup: nothing changes. The machine records the skip, so it doesn't
/// open by itself again; a failed record only means it may open next time.
fn skip(app: Signal<AppState>, setup: Setup) {
    let source = crate::features::run_view::capture(app);
    source.clone().spawn(async move {
        remember_seen().await;
        if source.revalidate_runtime().await.is_ok() {
            if let Ok(endpoint) = source.endpoint() {
                let _ = endpoint.complete_setup(SetupOutcome::Skipped).await;
            }
        }
    });
    let mut open = setup.open;
    open.set(false);
}

/// Start chatting: adds the picked folders as projects, saves the ticked SSH
/// keys as this machine's secrets by name, saves the model and access new
/// chats start with, records that setup finished, then opens a new chat. A
/// folder added before a failure is not added again on a retry, and a key
/// already saved under its name stays as it is.
fn finish(
    app: Signal<AppState>,
    setup: Setup,
    mut picked: Signal<Vec<Folder>>,
    keys: Vec<SshKeySelection>,
    model: Option<DefaultRuntimeSelection>,
    access: AccessScope,
    mut busy: Signal<bool>,
) {
    if *busy.peek() {
        return;
    }
    // New chats on this device start with it; the machine keeps it too.
    crate::features::settings::general_preferences::set_default_access(access);
    busy.set(true);
    let source = crate::features::run_view::capture(app);
    source.clone().spawn(async move {
        let mut added = false;
        let result = async {
            source.revalidate_runtime().await?;
            let endpoint = source.endpoint()?;
            let folders = picked.peek().clone();
            for folder in folders {
                endpoint
                    .open_project(
                        ProjectTarget::Create {
                            title: folder.title.clone(),
                            path: folder.path.clone(),
                        },
                        None,
                    )
                    .await?;
                added = true;
                picked.write().retain(|item| item.path != folder.path);
            }
            if !keys.is_empty() {
                endpoint.import_ssh_keys(keys).await?;
            }
            if let Some(model) = model {
                endpoint
                    .save_setup_defaults(SetupDefaults { model, access })
                    .await?;
            }
            endpoint.complete_setup(SetupOutcome::Finished).await?;
            Ok::<_, ClientError>(())
        }
        .await;
        if result.is_ok() {
            remember_seen().await;
        }
        if let Ok(mut flag) = busy.try_write() {
            *flag = false;
        }
        if !source.runtime_current() {
            return;
        }
        if added {
            crate::features::projects::refresh(app);
        }
        match result {
            Ok(()) => {
                crate::features::configuration::reload(app);
                let mut open = setup.open;
                open.set(false);
                crate::features::conversations::start_new_chat(app);
            }
            Err(_) => crate::features::notice::show(app, "Couldn’t save your setup. Try again."),
        }
    });
}

#[cfg(test)]
mod tests;
