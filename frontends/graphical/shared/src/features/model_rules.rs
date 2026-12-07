//! AI › Models › Model overrides: rules for every model, one provider's models
//! or one model. Each opens its page. A narrower rule shows the wider rule's
//! value until it sets its own, and a set field has a button that makes it
//! follow the wider rule again. Every change saves at once through the
//! machine configuration (`preferences.model_rules`).
use crate::components::shared::dropdown::{Dropdown, DropdownOption};
use crate::features::conversations::composer::{RuntimePicker, RuntimePickerOption};
use crate::features::provider_catalog::state::RuntimePickerView as RuntimePickerKind;
use crate::features::settings::kit::{
    use_detail, DetailAction, DetailPage, MenuButton, MenuItem, MoreMenu, PhoneDetailPage, SkCard,
    SkIcon, SkRow, SkSection, SkSeg, SkSwitch,
};
use crate::models::AppState;
use crate::primitives::controls::{Button, Input};
use dioxus::prelude::*;
use kanto_contracts::configuration::{Codemode, CompactionMode};
use kanto_contracts::providers::model_rules::{
    valid_compact_at, ModelPromptBlock, ModelPromptSource, ModelRule, ModelRules, PromptPart,
    SummaryModel, DEFAULT_COMPACTION_PROMPT, DEFAULT_COMPACT_AT, MIN_CONTEXT_LIMIT,
};

/// Detail routes of this section start with this, so the pools on the same
/// page leave them alone.
pub(crate) const ROUTE: &str = "rule:";
/// The section's slug, for the phone's routes.
const SECTION: &str = "model-overrides";

const STYLE: &str = r#"
.mr-part { padding: 10px 12px 4px; color: var(--muted); font: 500 var(--text-caption)/16px var(--ui-font); }
.mr-part:not(:first-child) { border-top: 1px solid var(--line); }
.mr-end { display: flex; align-items: center; gap: 6px; }
.sk-group-icon .settings-provider-mark { width: 16px; height: 16px; }
.sk-group-icon .settings-provider-mark svg { width: 14px; height: 14px; }
.sk-row-icon > .settings-provider-mark { width: 20px; height: 20px; }
.sk-row-icon > .settings-provider-mark svg { width: 16px; height: 16px; }
"#;

/// Who a rule is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ModelScope {
    All,
    Provider(String),
    /// A model's rule is shared by every provider serving that id; the
    /// provider says which provider rule it follows where it sets nothing.
    Model {
        provider_id: String,
        model_id: String,
    },
}

impl ModelScope {
    pub(crate) fn route(&self) -> String {
        match self {
            Self::All => format!("{ROUTE}all"),
            Self::Provider(id) => format!("{ROUTE}provider:{id}"),
            Self::Model {
                provider_id,
                model_id,
            } => format!("{ROUTE}model:{provider_id}:{model_id}"),
        }
    }

    pub(crate) fn parse(item: &str) -> Option<Self> {
        let rest = item.strip_prefix(ROUTE)?;
        if rest == "all" {
            return Some(Self::All);
        }
        if let Some(id) = rest.strip_prefix("provider:") {
            return (!id.is_empty()).then(|| Self::Provider(id.to_owned()));
        }
        let (provider_id, model_id) = rest.strip_prefix("model:")?.split_once(':')?;
        (!provider_id.is_empty() && !model_id.is_empty()).then(|| Self::Model {
            provider_id: provider_id.to_owned(),
            model_id: model_id.to_owned(),
        })
    }

    /// What this rule sets itself.
    pub(crate) fn rule(&self, rules: &ModelRules) -> ModelRule {
        match self {
            Self::All => rules.all.clone(),
            Self::Provider(id) => rules.providers.get(id).cloned().unwrap_or_default(),
            Self::Model { model_id, .. } => rules.models.get(model_id).cloned().unwrap_or_default(),
        }
    }

    pub(crate) fn put(&self, rules: &mut ModelRules, rule: ModelRule) {
        match self {
            Self::All => rules.all = rule,
            Self::Provider(id) => {
                rules.providers.insert(id.clone(), rule);
            }
            Self::Model { model_id, .. } => {
                rules.models.insert(model_id.clone(), rule);
            }
        }
        rules.remove_empty_scopes();
    }

    /// What it shows where it sets nothing: the wider rules, then Kanto's.
    fn inherited(&self, rules: &ModelRules) -> ModelRule {
        let mut wider = rules.clone();
        self.put(&mut wider, ModelRule::default());
        let (provider, model) = match self {
            Self::All => ("", ""),
            Self::Provider(id) => (id.as_str(), ""),
            Self::Model {
                provider_id,
                model_id,
            } => (provider_id.as_str(), model_id.as_str()),
        };
        wider.resolve(provider, model)
    }

    /// The rule this one follows, in words; empty for every model.
    fn wider(&self) -> String {
        match self {
            Self::All => String::new(),
            Self::Provider(_) => "Every model".into(),
            Self::Model { provider_id, .. } => {
                format!("All {} models", provider_label(provider_id))
            }
        }
    }
}

fn provider_label(provider_id: &str) -> String {
    crate::features::quota_usage::provider_name(provider_id)
}

fn codemode_label(mode: Codemode) -> &'static str {
    match mode {
        Codemode::Off => "Off",
        Codemode::On => "On",
        Codemode::Only => "Only",
    }
}

fn codemode_meta(mode: Codemode) -> &'static str {
    match mode {
        Codemode::Off => "Calls the tools one at a time",
        Codemode::On => "Tools, plus scripts that call them",
        Codemode::Only => "Writes one script that calls the tools",
    }
}

const CODEMODES: [Codemode; 3] = [Codemode::Off, Codemode::On, Codemode::Only];

fn agent_block_id(part: PromptPart) -> &'static str {
    match part {
        PromptPart::System => "agent-system",
        PromptPart::Reminder => "agent-reminder",
    }
}

/// A stack as it shows: the system part, then the reminder part, each with
/// the agent's own part in it (by default its whole system prompt, then its
/// whole reminder prompt).
fn model_stack(blocks: &[ModelPromptBlock]) -> Vec<ModelPromptBlock> {
    let mut out = blocks.to_vec();
    out.sort_by_key(|block| block.part);
    for part in [PromptPart::System, PromptPart::Reminder] {
        if out
            .iter()
            .any(|block| block.part == part && block.source == ModelPromptSource::Agent)
        {
            continue;
        }
        let at = out
            .iter()
            .filter(|block| block.part == PromptPart::System)
            .count();
        out.insert(
            at,
            ModelPromptBlock {
                id: agent_block_id(part).into(),
                part,
                on: true,
                source: ModelPromptSource::Agent,
            },
        );
    }
    out
}

/// Moves a block one place up or down within its part.
fn move_block(stack: &mut [ModelPromptBlock], id: &str, up: bool) {
    let Some(at) = stack.iter().position(|block| block.id == id) else {
        return;
    };
    let part = stack[at].part;
    let other = if up {
        stack[..at].iter().rposition(|block| block.part == part)
    } else {
        stack[at + 1..]
            .iter()
            .position(|block| block.part == part)
            .map(|offset| at + 1 + offset)
    };
    if let Some(other) = other {
        stack.swap(at, other);
    }
}

/// Adds a library prompt at the end of a part.
fn add_block(stack: &mut Vec<ModelPromptBlock>, part: PromptPart, prompt_id: String) {
    let at = stack
        .iter()
        .rposition(|block| block.part == part)
        .map_or_else(
            || stack.iter().filter(|block| block.part < part).count(),
            |at| at + 1,
        );
    stack.insert(
        at,
        ModelPromptBlock {
            id: format!("block-{}", crate::features::secrets::new_id()),
            part,
            on: true,
            source: ModelPromptSource::Prompt { prompt_id },
        },
    );
}

/// What a rule sets itself, in short notes.
fn summary(rule: &ModelRule) -> String {
    let mut notes: Vec<String> = Vec::new();
    if let Some(mode) = rule.codemode {
        notes.push(format!("Codemode {}", codemode_label(mode)));
    }
    if let Some(blocks) = &rule.prompts {
        // Its own stack replaces the wider one's, even when it adds nothing.
        let added = blocks
            .iter()
            .filter(|block| block.on && matches!(block.source, ModelPromptSource::Prompt { .. }))
            .count();
        notes.push(match added {
            0 => "No model prompts".into(),
            1 => "1 prompt".into(),
            n => format!("{n} prompts"),
        });
        let sent: Vec<_> = model_stack(blocks)
            .into_iter()
            .filter(|block| block.on)
            .collect();
        if !sent.iter().any(|block| {
            block.part == PromptPart::System && block.source == ModelPromptSource::Agent
        }) {
            notes.push("No agent system prompt".into());
        }
        if !sent.iter().any(|block| block.part == PromptPart::Reminder) {
            notes.push("No reminders".into());
        }
    }
    if rule.context_limit.is_some() || rule.compact_at.is_some() {
        notes.push("Limits".into());
    }
    if let Some(mode) = rule.compaction {
        notes.push(match mode {
            CompactionMode::Provider => "Provider compacts".into(),
            CompactionMode::Kanto => "Kanto compacts".into(),
        });
    }
    match &rule.summary_model {
        Some(SummaryModel::ThisModel) => notes.push("Summary by this model".into()),
        Some(SummaryModel::Model { model_id, .. }) => notes.push(format!("Summary by {model_id}")),
        None => {}
    }
    if rule.summary_prompt.is_some() {
        notes.push("Own summary prompt".into());
    }
    notes.join(", ")
}

/// One provider's chat models, as the signed-in accounts list them.
#[derive(Clone, PartialEq)]
struct Group {
    provider_id: String,
    label: String,
    models: Vec<(String, String, Option<u64>)>,
}

fn groups(state: &AppState, needle: &str) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for ((provider_id, _), catalog) in &state.account_catalogs {
        let label = provider_label(provider_id);
        let group = match groups
            .iter_mut()
            .position(|group| &group.provider_id == provider_id)
        {
            Some(at) => &mut groups[at],
            None => {
                groups.push(Group {
                    provider_id: provider_id.clone(),
                    label: label.clone(),
                    models: Vec::new(),
                });
                groups.last_mut().expect("just pushed")
            }
        };
        for model in catalog
            .models
            .iter()
            .filter(|model| model.is_conversation())
        {
            if !format!("{} {} {label}", model.label, model.id)
                .to_lowercase()
                .contains(needle)
            {
                continue;
            }
            let window = model.capabilities.context_window.value().copied();
            match group.models.iter_mut().find(|(id, ..)| *id == model.id) {
                Some(entry) => entry.2 = entry.2.max(window),
                None => group
                    .models
                    .push((model.id.clone(), model.label.clone(), window)),
            }
        }
    }
    groups.retain(|group| !group.models.is_empty());
    groups.sort_by(|a, b| a.label.cmp(&b.label));
    groups
}

/// The biggest context window among a rule's models: its limit can't go past
/// it. 0 when no catalog says.
fn rule_window(state: &AppState, scope: &ModelScope) -> u64 {
    state
        .account_catalogs
        .iter()
        .filter(|((provider_id, _), _)| match scope {
            ModelScope::All => true,
            ModelScope::Provider(id) => provider_id == id,
            ModelScope::Model { .. } => true,
        })
        .flat_map(|(_, catalog)| catalog.models.iter())
        .filter(|model| match scope {
            ModelScope::Model { model_id, .. } => &model.id == model_id,
            _ => model.is_conversation(),
        })
        .filter_map(|model| model.capabilities.context_window.value().copied())
        .max()
        .unwrap_or(0)
}

/// Why a limit can't be saved, if anything.
fn limit_problem(
    limit: Option<u64>,
    compact_at: Option<u8>,
    window: u64,
    one: bool,
) -> Option<String> {
    if let Some(limit) = limit {
        if limit < MIN_CONTEXT_LIMIT {
            return Some("Context limit must be at least 1,024 tokens.".into());
        }
        if window > 0 && limit > window {
            let these = if one { "this model" } else { "these models" };
            return Some(format!("Up to {} for {these}.", grouped(window)));
        }
    }
    if compact_at.is_some_and(|percent| !valid_compact_at(percent)) {
        return Some("Compact at must be a whole number from 10 to 100%.".into());
    }
    None
}

fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

#[component]
pub(crate) fn ModelRulesPanel(
    app: Signal<AppState>,
    #[props(default = true)] active: bool,
    #[props(default = true)] compact: bool,
    /// Phone: the rule open by route.
    #[props(default)]
    phone_item: Option<String>,
) -> Element {
    let detail = use_detail();
    let navigator = use_navigator();
    let mut query = use_signal(String::new);
    let catalogs_open = use_memo(use_reactive!(|active| active));
    crate::features::provider_catalog::use_picker_refresh(catalogs_open, app);
    let item = if compact { phone_item } else { detail.item() };
    if let Some(scope) = item.as_deref().and_then(ModelScope::parse) {
        return rsx! {
            ModelRulePage { key: "{scope.route()}", app, scope, compact,
                on_close: move |_| if compact { crate::features::settings::close_phone_item(navigator, SECTION) } else { detail.close() } }
        };
    }
    let open = move |scope: ModelScope| {
        if compact {
            crate::features::settings::open_phone_item(navigator, SECTION, scope.route());
        } else {
            detail.open(scope.route());
        }
    };
    let needle = query().trim().to_lowercase();
    let state = app.read();
    let rules = state.preferences.model_rules.clone();
    let shown = groups(&state, &needle);
    let catalogs_empty = state.account_catalogs.is_empty();
    drop(state);
    let all = rules.all.clone();
    let mut defaults = vec![match all.codemode() {
        Codemode::Off => "Tool calls".to_owned(),
        Codemode::On => "Tools and scripts".to_owned(),
        Codemode::Only => "Scripts only".to_owned(),
    }];
    if let Some(SummaryModel::Model { model_id, .. }) = &all.summary_model {
        defaults.push(format!("Summary by {model_id}"));
    }
    let defaults = defaults.join(", ");
    rsx! {
        style { dangerous_inner_html: STYLE }
        SkSection { title: "Defaults",
            SkCard {
                SkRow { title: "Defaults for every model", icon: "layers", meta: defaults,
                    onclick: move |_| open(ModelScope::All) }
            }
        }
        Input { class: "sk-input sk-list-search", r#type: "search", aria_label: "Search models", placeholder: "Search models",
            value: query(), oninput: move |e: FormEvent| query.set(e.value()) }
        for group in shown.clone() {
            section { key: "{group.provider_id}", aria_label: group.label.clone(),
                div { class: "sk-section-head sk-group-head",
                    h2 {
                        span { class: "sk-group-icon", ProviderMark { provider_id: group.provider_id.clone() } }
                        "{group.label}" span { class: "sk-count", "{group.models.len()}" }
                    }
                }
                SkCard {
                    SkRow { title: format!("All {} models", group.label), icon: "layers",
                        meta: {
                            let own = summary(&rules.providers.get(&group.provider_id).cloned().unwrap_or_default());
                            if own.is_empty() { "Follows every model".to_owned() } else { own }
                        },
                        onclick: { let id = group.provider_id.clone(); move |_| open(ModelScope::Provider(id.clone())) } }
                    for (model_id, label, window) in group.models.clone() {
                        SkRow { key: "{model_id}", title: label,
                            leading: rsx! { span { class: "sk-row-icon", ProviderMark { provider_id: group.provider_id.clone() } } },
                            meta: {
                                let own = summary(&rules.models.get(&model_id).cloned().unwrap_or_default());
                                if !own.is_empty() { own } else { window.map(|w| format!("{}K context", w / 1024)).unwrap_or_default() }
                            },
                            onclick: {
                                let scope = ModelScope::Model { provider_id: group.provider_id.clone(), model_id: model_id.clone() };
                                move |_| open(scope.clone())
                            } }
                    }
                }
            }
        }
        if shown.is_empty() {
            SkCard {
                p { class: "sk-empty-line",
                    if catalogs_empty { "No models yet. Sign in to a provider first." } else { "No models match" }
                }
            }
        }
    }
}

/// A provider's logo, or nothing for one Kanto doesn't know.
#[component]
fn ProviderMark(provider_id: String) -> Element {
    match kanto_contracts::providers::inventory::find_provider(&provider_id) {
        Some(provider) => {
            rsx! { crate::features::provider_settings::ProviderLogo { logo_svg: provider.logo_svg } }
        }
        None => rsx! {},
    }
}

/// The ⟲ next to a field this rule sets: follow the wider rule again.
#[component]
fn Follow(label: String, shown: bool, disabled: bool, on_follow: EventHandler<()>) -> Element {
    if !shown {
        return rsx! {};
    }
    rsx! {
        Button { r#type: "button", class: "sk-icon-btn", aria_label: label.clone(), title: label, disabled,
            onclick: move |_| on_follow.call(()),
            SkIcon { name: "refresh" }
        }
    }
}

/// A change to the open rule, applied to the rule as it is when it runs.
type Change = std::rc::Rc<dyn Fn(&mut ModelRule)>;

fn change(edit: Callback<Change>, f: impl Fn(&mut ModelRule) + 'static) {
    edit.call(std::rc::Rc::new(f));
}

/// A number field's text: empty follows the wider rule.
fn parse_number<T: std::str::FromStr>(text: &str) -> Result<Option<T>, ()> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    text.parse().map(Some).map_err(|_| ())
}

fn first_line(body: &str) -> Option<String> {
    body.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

/// One rule's page: tools, its prompt stack, then context.
#[component]
fn ModelRulePage(
    app: Signal<AppState>,
    scope: ModelScope,
    compact: bool,
    on_close: EventHandler<()>,
) -> Element {
    let library = crate::features::prompts::use_library(app, true);
    let mut saved = use_signal(|| false);
    let mut problem = use_signal(|| None::<String>);
    let mut summary_open = use_signal(|| false);
    let navigator = use_navigator();
    let saving_scope = scope.clone();
    let save = use_callback(move |rule: ModelRule| {
        let receipt =
            crate::features::configuration::set_model_rule(app, saving_scope.clone(), rule);
        spawn(async move {
            if receipt.await.is_ok() {
                saved.set(true);
                futures_timer::Delay::new(std::time::Duration::from_millis(1500)).await;
                saved.set(false);
            }
        });
    });
    let state = app.read();
    let disabled = state.configuration_pending
        || state.configuration_edit.composing
        || state.configuration.is_none();
    let rules = state.preferences.model_rules.clone();
    let window = rule_window(&state, &scope);
    let offered_by = match &scope {
        ModelScope::Model {
            provider_id,
            model_id,
        } => state
            .auth
            .accounts
            .iter()
            .filter(|account| {
                &account.provider_id == provider_id
                    && state
                        .account_catalogs
                        .get(&(account.provider_id.clone(), account.id.clone()))
                        .is_some_and(|catalog| {
                            catalog.models.iter().any(|model| &model.id == model_id)
                        })
            })
            .map(|account| account.label.clone())
            .collect::<Vec<_>>()
            .join(", "),
        _ => String::new(),
    };
    // Summary model choices: this model, or any chat model a signed-in account lists.
    let mut summary_models = vec![RuntimePickerOption {
        value: String::new(),
        provider_id: None,
        label: "This model".into(),
        detail: String::new(),
        notice: None,
        group: Some("This model"),
    }];
    for ((provider_id, _), catalog) in &state.account_catalogs {
        for model in catalog
            .models
            .iter()
            .filter(|model| model.is_conversation())
        {
            let value = format!("{provider_id}\n{}", model.id);
            if !summary_models.iter().any(|option| option.value == value) {
                summary_models.push(RuntimePickerOption {
                    value,
                    provider_id: Some(provider_id.clone()),
                    label: model.label.clone(),
                    detail: provider_label(provider_id),
                    notice: None,
                    group: None,
                });
            }
        }
    }
    drop(state);
    let rule = scope.rule(&rules);
    let inherited = scope.inherited(&rules);
    // Every edit starts from the rule as this render shows it.
    let current = rule.clone();
    let edit = use_callback(move |apply: Change| {
        let mut next = current.clone();
        apply.as_ref()(&mut next);
        save.call(next);
    });
    let wide = scope == ModelScope::All;
    let one = matches!(scope, ModelScope::Model { .. });
    let wider = scope.wider();
    let follow = if wider.ends_with('s') {
        format!("Use {wider}' setting")
    } else {
        format!("Use {wider}'s setting")
    };
    let (title, subtitle) = match &scope {
        ModelScope::All => (
            "Defaults for every model".to_owned(),
            "Every model follows these unless it has its own".to_owned(),
        ),
        ModelScope::Provider(id) => (
            format!("All {} models", provider_label(id)),
            "Every model from this provider".to_owned(),
        ),
        ModelScope::Model {
            provider_id,
            model_id,
        } => (model_id.clone(), provider_label(provider_id)),
    };

    let codemode = rule.codemode.unwrap_or_else(|| inherited.codemode());
    let stack = model_stack(
        rule.prompts
            .as_ref()
            .or(inherited.prompts.as_ref())
            .map(Vec::as_slice)
            .unwrap_or_default(),
    );
    let method = rule.compaction.unwrap_or_else(|| inherited.compaction());
    let by_provider = method == CompactionMode::Provider;
    let summary_model = rule
        .summary_model
        .clone()
        .or(inherited.summary_model.clone())
        .unwrap_or(SummaryModel::ThisModel);
    let summary_value = match &summary_model {
        SummaryModel::ThisModel => String::new(),
        SummaryModel::Model {
            provider_id,
            model_id,
        } => format!("{provider_id}\n{model_id}"),
    };
    if let SummaryModel::Model { model_id, .. } = &summary_model {
        if !summary_models
            .iter()
            .any(|option| option.value == summary_value)
        {
            summary_models.push(RuntimePickerOption {
                value: summary_value.clone(),
                provider_id: None,
                label: model_id.clone(),
                detail: String::new(),
                notice: None,
                group: Some("Not signed in"),
            });
        }
    }
    let summary_label = summary_models
        .iter()
        .find(|option| option.value == summary_value)
        .map_or_else(|| "This model".to_owned(), |option| option.label.clone());
    let prompts: Vec<_> = library
        .read()
        .view
        .as_ref()
        .map(|view| view.prompts.clone())
        .unwrap_or_default();
    let summary_prompt = rule
        .summary_prompt
        .clone()
        .or(inherited.summary_prompt.clone())
        .unwrap_or_else(|| DEFAULT_COMPACTION_PROMPT.to_owned());
    let mut prompt_options: Vec<_> = prompts
        .iter()
        .map(|prompt| DropdownOption {
            value: prompt.id.clone(),
            label: prompt.name.clone(),
        })
        .collect();
    prompt_options.sort_by(|a, b| a.label.cmp(&b.label));
    let chosen_prompt = prompts.iter().find(|prompt| prompt.id == summary_prompt);
    let summary_prompt_meta = chosen_prompt
        .and_then(|prompt| first_line(&prompt.body))
        .unwrap_or_else(|| "What the summary keeps".to_owned());
    let summary_prompt_value = if chosen_prompt.is_some() {
        summary_prompt
    } else {
        String::new()
    };
    let limit_placeholder = inherited
        .context_limit
        .or((window > 0).then_some(window))
        .map_or_else(|| "Full".to_owned(), |limit| limit.to_string());
    let compact_placeholder = inherited
        .compact_at
        .unwrap_or(DEFAULT_COMPACT_AT)
        .to_string();
    let saved_limit = rule.context_limit;
    let saved_compact_at = rule.compact_at;

    let menu = if rule != ModelRule::default() {
        let reset = EventHandler::new(move |()| save.call(ModelRule::default()));
        let (label, confirm, description) = if wide {
            (
                "Reset to Kanto defaults".to_owned(),
                "Reset to Kanto defaults?".to_owned(),
                "Every setting here goes back to Kanto's.".to_owned(),
            )
        } else {
            (
                "Reset to default".to_owned(),
                format!("Reset {title}?"),
                format!("Everything set here goes. It follows {wider} again."),
            )
        };
        vec![DetailAction::new(label, reset)
            .icon("refresh")
            .danger(confirm, description, "Reset")]
    } else {
        Vec::new()
    };
    let lead = rsx! { span { class: "sk-hero-icon", SkIcon { name: "layers", size: 20 } } };

    let body = rsx! {
        style { dangerous_inner_html: STYLE }
        if !offered_by.is_empty() {
            SkSection { title: "Available on",
                SkCard { SkRow { title: offered_by.clone(), icon: "key" } }
            }
        }
        SkSection { title: "Tools",
            SkCard {
                SkRow { title: "Codemode", icon: "code", meta: codemode_meta(codemode),
                    end: rsx! {
                        div { class: "mr-end",
                            Follow { label: follow.clone(), shown: !wide && rule.codemode.is_some(), disabled,
                                on_follow: move |_| change(edit, |r| r.codemode = None) }
                            SkSeg { label: "Codemode", labels: CODEMODES.iter().map(|mode| codemode_label(*mode)).collect::<Vec<_>>(),
                                selected: CODEMODES.iter().position(|mode| *mode == codemode), disabled,
                                on_change: move |index: usize| {
                                    let mode = CODEMODES[index];
                                    change(edit, move |r| r.codemode = Some(mode));
                                } }
                        }
                    } }
            }
        }
        SkSection { title: "Prompts",
            actions: rsx! {
                Follow { label: follow.clone(), shown: !wide && rule.prompts.is_some(), disabled,
                    on_follow: move |_| change(edit, |r| r.prompts = None) }
            },
            SkCard {
                for part in [PromptPart::System, PromptPart::Reminder] {
                    PromptPartRows { key: "{part:?}", part, stack: stack.clone(), prompts: prompts.clone(), disabled,
                        on_change: move |next: Vec<ModelPromptBlock>| change(edit, move |r| r.prompts = Some(next.clone())) }
                }
            }
        }
        SkSection { title: "Context",
            SkCard {
                SkRow { title: "Context limit", icon: "database",
                    end: rsx! {
                        div { class: "mr-end",
                            span { class: "sk-suffix",
                                Input { class: "sk-input sk-control-narrow", r#type: "number", min: "1024", step: "1024",
                                    aria_label: "Context limit in tokens", placeholder: limit_placeholder,
                                    value: rule.context_limit.map(|n| n.to_string()).unwrap_or_default(), disabled,
                                    onchange: move |e: FormEvent| {
                                        let parsed = parse_number::<u64>(&e.value());
                                        match parsed {
                                            Ok(limit) => match limit_problem(limit, None, window, one) {
                                                Some(message) => problem.set(Some(message)),
                                                None => {
                                                    problem.set(None);
                                                    if limit != saved_limit { change(edit, move |r| r.context_limit = limit) }
                                                }
                                            },
                                            Err(()) => problem.set(Some("Context limit must be a whole number of tokens.".into())),
                                        }
                                    } }
                                small { "tokens" }
                            }
                            Follow { label: follow.clone(), shown: !wide && rule.context_limit.is_some(), disabled,
                                on_follow: move |_| { problem.set(None); change(edit, |r| r.context_limit = None) } }
                        }
                    } }
                SkRow { title: "Compact at", icon: "layers",
                    end: rsx! {
                        div { class: "mr-end",
                            span { class: "sk-suffix",
                                Input { class: "sk-input sk-control-narrow", r#type: "number", min: "10", max: "100",
                                    aria_label: "Compact at percent", placeholder: compact_placeholder,
                                    value: rule.compact_at.map(|n| n.to_string()).unwrap_or_default(), disabled,
                                    onchange: move |e: FormEvent| {
                                        match parse_number::<u8>(&e.value()) {
                                            Ok(percent) => match limit_problem(None, percent, window, one) {
                                                Some(message) => problem.set(Some(message)),
                                                None => {
                                                    problem.set(None);
                                                    if percent != saved_compact_at { change(edit, move |r| r.compact_at = percent) }
                                                }
                                            },
                                            Err(()) => problem.set(Some("Compact at must be a whole number from 10 to 100%.".into())),
                                        }
                                    } }
                                small { "%" }
                            }
                            Follow { label: follow.clone(), shown: !wide && rule.compact_at.is_some(), disabled,
                                on_follow: move |_| { problem.set(None); change(edit, |r| r.compact_at = None) } }
                        }
                    } }
                SkRow { title: "Compacted by", icon: "minimize",
                    meta: if by_provider { "The provider compacts on its server where it can" } else { "Kanto writes a summary with the model and prompt below" },
                    end: rsx! {
                        div { class: "mr-end",
                            Follow { label: follow.clone(), shown: !wide && rule.compaction.is_some(), disabled,
                                on_follow: move |_| change(edit, |r| r.compaction = None) }
                            SkSeg { label: "Compacted by", labels: vec!["Kanto", "Provider"], selected: Some(usize::from(by_provider)), disabled,
                                on_change: move |index: usize| {
                                    let mode = if index == 1 { CompactionMode::Provider } else { CompactionMode::Kanto };
                                    change(edit, move |r| r.compaction = Some(mode));
                                } }
                        }
                    } }
                if !by_provider {
                    SkRow { title: "Summary model", icon: "brain", meta: "Writes the summary when a chat compacts",
                        end: rsx! {
                            div { class: "mr-end",
                                Follow { label: follow.clone(), shown: !wide && rule.summary_model.is_some(), disabled,
                                    on_follow: move |_| change(edit, |r| r.summary_model = None) }
                                RuntimePicker { kind: RuntimePickerKind::Model, field: true, label: summary_label.clone(), aria_label: "Summary model",
                                    open: summary_open(), disabled, options: summary_models, selected_value: summary_value,
                                    on_toggle: move |_| summary_open.toggle(), on_close: move |_| summary_open.set(false),
                                    on_select: move |next: String| {
                                        summary_open.set(false);
                                        let model = match next.split_once('\n') {
                                            Some((provider_id, model_id)) => SummaryModel::Model { provider_id: provider_id.into(), model_id: model_id.into() },
                                            None => SummaryModel::ThisModel,
                                        };
                                        change(edit, move |r| r.summary_model = Some(model.clone()));
                                    } }
                            }
                        } }
                    SkRow { title: "Summary prompt", icon: "prompt", meta: summary_prompt_meta,
                        end: rsx! {
                            div { class: "mr-end",
                                Follow { label: follow.clone(), shown: !wide && rule.summary_prompt.is_some(), disabled,
                                    on_follow: move |_| change(edit, |r| r.summary_prompt = None) }
                                Dropdown { value: summary_prompt_value.clone(), options: prompt_options, aria_label: "Summary prompt",
                                    placeholder: "Choose a prompt".to_owned(), disabled,
                                    on_change: move |next: String| change(edit, move |r| r.summary_prompt = Some(next.clone())) }
                                if !summary_prompt_value.is_empty() {
                                    Button { r#type: "button", class: "sk-icon-btn", aria_label: "Edit in library", title: "Edit in library",
                                        onclick: { let id = summary_prompt_value.clone(); move |_| {
                                            navigator.push(crate::routes::AppRoute::SettingsDetail { section: "prompts".into(), item: id.clone() });
                                        } },
                                        SkIcon { name: "edit", size: 14 } }
                                }
                            }
                        } }
                }
            }
            if let Some(message) = problem() { p { class: "sk-alert", role: "alert", "{message}" } }
        }
    };
    if compact {
        rsx! {
            PhoneDetailPage { title, subtitle, lead, menu, saved: saved(), on_back: on_close, {body} }
        }
    } else {
        rsx! {
            DetailPage { title, subtitle, lead, menu, saved: saved(), on_close, {body} }
        }
    }
}

/// One part of a model's prompt stack: the agent's own part and the library
/// prompts sent before or after it. Each switches on and off and moves up or
/// down; a library prompt can be removed.
#[component]
fn PromptPartRows(
    part: PromptPart,
    stack: Vec<ModelPromptBlock>,
    prompts: Vec<kanto_contracts::prompts::LibraryPrompt>,
    disabled: bool,
    on_change: EventHandler<Vec<ModelPromptBlock>>,
) -> Element {
    let kind = match part {
        PromptPart::System => kanto_contracts::prompts::PromptKind::System,
        PromptPart::Reminder => kanto_contracts::prompts::PromptKind::Reminder,
    };
    let blocks: Vec<_> = stack
        .iter()
        .filter(|block| block.part == part)
        .cloned()
        .collect();
    // Add prompt lists the library, less what this part has and what every agent already gets here.
    let mut addable: Vec<MenuItem> = prompts
        .iter()
        .filter(|prompt| {
            !prompt.everyone.contains(&kind)
                && !blocks.iter().any(|block| {
                    matches!(&block.source, ModelPromptSource::Prompt { prompt_id } if *prompt_id == prompt.id)
                })
        })
        .map(|prompt| MenuItem::new(prompt.id.clone(), prompt.name.clone()))
        .collect();
    addable.sort_by(|a, b| a.label.cmp(&b.label));
    let count = blocks.len();
    let adding = stack.clone();
    rsx! {
        div { class: "mr-part", if part == PromptPart::System { "System prompt" } else { "Reminder prompt" } }
        for (index, block) in blocks.into_iter().enumerate() {
            PromptBlockRow { key: "{block.id}", block: block.clone(), stack: stack.clone(), prompts: prompts.clone(),
                first: index == 0, last: index + 1 == count, disabled, on_change }
        }
        MenuButton { label: "Add prompt", row: true, items: addable.clone(), disabled: disabled || addable.is_empty(),
            on_pick: move |prompt_id: String| {
                let mut next = adding.clone();
                add_block(&mut next, part, prompt_id);
                on_change.call(next);
            } }
    }
}

#[component]
fn PromptBlockRow(
    block: ModelPromptBlock,
    stack: Vec<ModelPromptBlock>,
    prompts: Vec<kanto_contracts::prompts::LibraryPrompt>,
    first: bool,
    last: bool,
    disabled: bool,
    on_change: EventHandler<Vec<ModelPromptBlock>>,
) -> Element {
    let (title, meta) = match &block.source {
        ModelPromptSource::Agent => (
            if block.part == PromptPart::System {
                "Agent's system prompt".to_owned()
            } else {
                "Agent's reminder prompt".to_owned()
            },
            "Set on each agent's page".to_owned(),
        ),
        ModelPromptSource::Prompt { prompt_id } => {
            match prompts.iter().find(|prompt| &prompt.id == prompt_id) {
                Some(prompt) => (
                    prompt.name.clone(),
                    first_line(&prompt.body).unwrap_or_else(|| "Nothing written yet".to_owned()),
                ),
                None => ("Removed prompt".to_owned(), String::new()),
            }
        }
    };
    let mut items = Vec::new();
    if !first {
        items.push(MenuItem::new("up", "Move up"));
    }
    if !last {
        items.push(MenuItem::new("down", "Move down"));
    }
    if matches!(block.source, ModelPromptSource::Prompt { .. }) {
        items.push(MenuItem::new("remove", "Remove").icon("trash").danger());
    }
    let toggled = stack.clone();
    let moved = stack;
    let toggle_id = block.id.clone();
    let menu_id = block.id.clone();
    rsx! {
        SkRow { title: title.clone(), meta, icon: "prompt",
            end: rsx! {
                div { class: "mr-end",
                    SkSwitch { label: format!("Send {title}"), value: block.on, disabled,
                        on_change: move |on: bool| {
                            let mut next = toggled.clone();
                            if let Some(block) = next.iter_mut().find(|b| b.id == toggle_id) {
                                block.on = on;
                            }
                            on_change.call(next);
                        } }
                    if !items.is_empty() {
                        MoreMenu { items, disabled,
                            on_pick: move |pick: String| {
                                let mut next = moved.clone();
                                match pick.as_str() {
                                    "up" => move_block(&mut next, &menu_id, true),
                                    "down" => move_block(&mut next, &menu_id, false),
                                    "remove" => next.retain(|b| b.id != menu_id),
                                    _ => return,
                                }
                                on_change.call(next);
                            } }
                    }
                }
            } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_read_back_and_skip_other_items() {
        for scope in [
            ModelScope::All,
            ModelScope::Provider("openai".into()),
            ModelScope::Model {
                provider_id: "openrouter".into(),
                model_id: "anthropic/claude:beta".into(),
            },
        ] {
            assert_eq!(ModelScope::parse(&scope.route()), Some(scope));
        }
        assert_eq!(ModelScope::parse("pool-1"), None);
        assert_eq!(ModelScope::parse("rule:model:openai"), None);
    }

    #[test]
    fn a_narrower_rule_shows_the_wider_value_until_it_sets_its_own() {
        let mut rules = ModelRules::default();
        rules.all.codemode = Some(Codemode::Off);
        rules.providers.insert(
            "openai".into(),
            ModelRule {
                compact_at: Some(70),
                ..ModelRule::default()
            },
        );
        let model = ModelScope::Model {
            provider_id: "openai".into(),
            model_id: "gpt".into(),
        };
        model.put(
            &mut rules,
            ModelRule {
                compact_at: Some(90),
                ..ModelRule::default()
            },
        );
        let inherited = model.inherited(&rules);
        assert_eq!(inherited.codemode, Some(Codemode::Off));
        assert_eq!(
            inherited.compact_at,
            Some(70),
            "the provider's, not its own"
        );
        assert_eq!(model.rule(&rules).compact_at, Some(90));
        // Following again removes the empty rule.
        model.put(&mut rules, ModelRule::default());
        assert!(rules.models.is_empty());
        assert_eq!(
            ModelScope::All.inherited(&rules).codemode,
            Some(Codemode::default())
        );
    }

    #[test]
    fn a_stack_always_holds_both_agent_parts_and_moves_stay_in_their_part() {
        let prompt = |id: &str, part| ModelPromptBlock {
            id: id.into(),
            part,
            on: true,
            source: ModelPromptSource::Prompt {
                prompt_id: id.into(),
            },
        };
        let mut stack = model_stack(&[
            prompt("r1", PromptPart::Reminder),
            prompt("s1", PromptPart::System),
        ]);
        let ids: Vec<_> = stack.iter().map(|b| b.id.as_str()).collect();
        assert_eq!(ids, ["s1", "agent-system", "agent-reminder", "r1"]);
        move_block(&mut stack, "agent-reminder", true);
        assert_eq!(
            stack[2].id, "agent-reminder",
            "the top of its part stays put"
        );
        move_block(&mut stack, "agent-system", true);
        assert_eq!(stack[0].id, "agent-system");
        add_block(&mut stack, PromptPart::System, "s2".into());
        assert_eq!(stack[2].part, PromptPart::System);
        assert!(
            matches!(&stack[2].source, ModelPromptSource::Prompt { prompt_id } if prompt_id == "s2")
        );
    }

    #[test]
    fn summaries_name_what_a_rule_sets_and_limits_are_checked() {
        assert_eq!(summary(&ModelRule::default()), "");
        let rule = ModelRule {
            codemode: Some(Codemode::On),
            prompts: Some(Vec::new()),
            compact_at: Some(50),
            ..ModelRule::default()
        };
        assert_eq!(summary(&rule), "Codemode On, No model prompts, Limits");
        assert!(limit_problem(Some(512), None, 0, true).is_some());
        assert_eq!(
            limit_problem(Some(300_000), None, 200_000, true).as_deref(),
            Some("Up to 200,000 for this model.")
        );
        assert!(limit_problem(None, Some(5), 0, false).is_some());
        assert_eq!(limit_problem(Some(8192), Some(80), 200_000, false), None);
    }
}
