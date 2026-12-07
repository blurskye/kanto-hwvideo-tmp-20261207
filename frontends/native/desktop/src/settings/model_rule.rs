//! One model rule's page, opened from AI › Models: every model, one provider's models, or one
//! model. Tools, the model's prompt stack, then context limits. On a narrower rule every control
//! shows the wider rule's value until it is set here; a set control has a button that makes it
//! follow the wider rule again. Choices save at once and typed limits after a pause; Reset sits in
//! the ⋯ menu and asks first.

use super::{
    catalog::Page,
    detail,
    layout::{
        self, alert, card, group, icon_button, input_at, row, row_icon, row_text, segment,
        segments, select_with_hint, switch, titled, SelectMenu, CONTROL, CONTROL_NARROW,
    },
    modal,
    models::{matches_query, Catalogs, ModelsPage, OpenAgents},
    prompt_stack::{
        block_foot, first_line, menu_action, menu_label, menu_line, read_only, text_link,
        DraggedBlock, OpenPrompt,
    },
    prompts::fresh_id,
};
use crate::{
    composer::input::{InputEvent, TextInput},
    icons,
    theme::{px, Theme, TEXT_BASE},
};
use gpui::{
    div, prelude::*, AnyElement, ClickEvent, Context, Div, Entity, FocusHandle, Focusable,
    FontWeight, SharedString, Subscription, Task, Window,
};
use kanto_client::configuration::ConfigurationConnection;
use kanto_client::prompts::PromptConnection;
use kanto_contracts::configuration::{Codemode, CompactionMode, Configuration};
use kanto_contracts::prompts::{LibraryPrompt, PromptKind};
use kanto_contracts::providers::inventory::{all_providers, find_provider};
use kanto_contracts::providers::model_rules::{
    valid_compact_at, ModelPromptBlock, ModelPromptSource, ModelRule, ModelRules, PromptPart,
    SummaryModel, MIN_CONTEXT_LIMIT,
};
use std::collections::HashSet;
use std::time::Duration;

/// How long typing in a limit pauses before it saves.
const AUTOSAVE: Duration = Duration::from_millis(600);
const SAVED_FOR: Duration = Duration::from_millis(1600);
/// The providers whose server compacts a chat itself.
const SERVER_COMPACTION: [&str; 1] = ["openai"];
const PARTS: [PromptPart; 2] = [PromptPart::System, PromptPart::Reminder];

/// Which models a rule covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RuleKey {
    All,
    Provider(String),
    /// One model, opened under the provider whose rule it follows.
    Model {
        id: String,
        provider: String,
    },
}

impl RuleKey {
    fn provider(&self) -> &str {
        match self {
            Self::All => "",
            Self::Provider(provider) | Self::Model { provider, .. } => provider,
        }
    }

    /// What the rule sets itself.
    pub(super) fn stored(&self, rules: &ModelRules) -> ModelRule {
        match self {
            Self::All => rules.all.clone(),
            Self::Provider(id) => rules.providers.get(id).cloned().unwrap_or_default(),
            Self::Model { id, .. } => rules.models.get(id).cloned().unwrap_or_default(),
        }
    }

    /// The rules with this rule set to `rule`; a rule that sets nothing is not kept.
    pub(super) fn put(&self, rules: &mut ModelRules, rule: ModelRule) {
        match self {
            Self::All => rules.all = rule,
            Self::Provider(id) => {
                rules.providers.insert(id.clone(), rule);
            }
            Self::Model { id, .. } => {
                rules.models.insert(id.clone(), rule);
            }
        }
        rules.remove_empty_scopes();
    }

    /// What the rule follows where it sets nothing, every field resolved.
    pub(super) fn inherited(&self, rules: &ModelRules) -> ModelRule {
        let mut wider = rules.clone();
        match self {
            Self::All => ModelRules::default().resolve("", ""),
            Self::Provider(id) => {
                wider.providers.remove(id);
                wider.resolve(id, "")
            }
            Self::Model { id, provider } => {
                wider.models.remove(id);
                wider.resolve(provider, id)
            }
        }
    }

    /// The wider rule's name, as "Use … setting" says it.
    pub(super) fn wider(&self) -> String {
        match self {
            Self::All => String::new(),
            Self::Provider(_) => "Every model".into(),
            Self::Model { provider, .. } => format!("All {} models", provider_label(provider)),
        }
    }
}

pub(super) fn provider_label(id: &str) -> &str {
    find_provider(id).map_or(id, |provider| provider.label)
}

pub(super) fn follow_label(wider: &str) -> String {
    if wider.ends_with('s') {
        format!("Use {wider}' setting")
    } else {
        format!("Use {wider}'s setting")
    }
}

fn compacts_on_server(provider: &str) -> bool {
    SERVER_COMPACTION.contains(&provider)
}

pub(super) fn codemode_label(mode: Codemode) -> &'static str {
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

/// What the Defaults row says about every model's tools.
pub(super) fn codemode_short(mode: Codemode) -> &'static str {
    match mode {
        Codemode::Off => "Tool calls",
        Codemode::On => "Tools and scripts",
        Codemode::Only => "Scripts only",
    }
}

/// `1,048,576`.
fn grouped_digits(value: u64) -> String {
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

/// A typed context limit. `window` is the most the rule's models take (0: no cap); `one` says
/// the rule is one model.
pub(super) fn parse_limit(text: &str, window: u64, one: bool) -> Result<Option<u64>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let Ok(limit) = text.parse::<u64>() else {
        return Err("Context limit must be a whole number of tokens.".into());
    };
    if limit < MIN_CONTEXT_LIMIT {
        return Err("Context limit must be at least 1,024 tokens.".into());
    }
    if window > 0 && limit > window {
        let models = if one { "this model" } else { "these models" };
        return Err(format!("Up to {} for {models}.", grouped_digits(window)));
    }
    Ok(Some(limit))
}

pub(super) fn parse_compact_at(text: &str) -> Result<Option<u8>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    text.parse::<u8>()
        .ok()
        .filter(|percent| valid_compact_at(*percent))
        .map(Some)
        .ok_or_else(|| "Compact at must be a whole number from 10 to 100%.".into())
}

fn agent_block(part: PromptPart) -> ModelPromptBlock {
    let id = match part {
        PromptPart::System => "agent-system",
        PromptPart::Reminder => "agent-reminder",
    };
    ModelPromptBlock {
        id: id.into(),
        part,
        on: true,
        source: ModelPromptSource::Agent,
    }
}

fn is_agent(block: &ModelPromptBlock) -> bool {
    block.source == ModelPromptSource::Agent
}

/// A model's stack as it shows: both of the agent's own parts are always in it.
pub(super) fn model_stack(blocks: &[ModelPromptBlock]) -> Vec<ModelPromptBlock> {
    let mut out = blocks.to_vec();
    for part in PARTS {
        if out
            .iter()
            .any(|block| is_agent(block) && block.part == part)
        {
            continue;
        }
        let at = out
            .iter()
            .filter(|block| block.part == PromptPart::System)
            .count();
        out.insert(at, agent_block(part));
    }
    out
}

/// The stack with block `id` at `index` of `part`, system blocks first. The agent's own part
/// stays in its part.
pub(super) fn moved(
    blocks: &[ModelPromptBlock],
    id: &str,
    part: PromptPart,
    index: usize,
) -> Vec<ModelPromptBlock> {
    let Some(block) = blocks.iter().find(|block| block.id == id) else {
        return blocks.to_vec();
    };
    if is_agent(block) && block.part != part {
        return blocks.to_vec();
    }
    let mut block = block.clone();
    block.part = part;
    let rest: Vec<&ModelPromptBlock> = blocks.iter().filter(|entry| entry.id != id).collect();
    let in_part = |part: PromptPart| {
        rest.iter()
            .filter(|entry| entry.part == part)
            .map(|entry| (*entry).clone())
            .collect::<Vec<_>>()
    };
    let mut system = in_part(PromptPart::System);
    let mut reminders = in_part(PromptPart::Reminder);
    let target = match part {
        PromptPart::System => &mut system,
        PromptPart::Reminder => &mut reminders,
    };
    target.insert(index.min(target.len()), block);
    system.extend(reminders);
    system
}

/// Moving a block to the other part puts it at that part's end.
pub(super) fn send_as(
    blocks: &[ModelPromptBlock],
    id: &str,
    part: PromptPart,
) -> Vec<ModelPromptBlock> {
    if blocks
        .iter()
        .any(|block| block.id == id && block.part == part)
    {
        return blocks.to_vec();
    }
    let count = blocks.iter().filter(|block| block.part == part).count();
    moved(blocks, id, part, count)
}

fn kind(part: PromptPart) -> PromptKind {
    match part {
        PromptPart::System => PromptKind::System,
        PromptPart::Reminder => PromptKind::Reminder,
    }
}

/// Whether the part already sends this library prompt.
fn holds(stack: &[ModelPromptBlock], part: PromptPart, prompt_id: &str) -> bool {
    stack.iter().any(|block| match &block.source {
        ModelPromptSource::Prompt { prompt_id: held } => block.part == part && held == prompt_id,
        ModelPromptSource::Agent => false,
    })
}

/// What a rule sets itself, in short notes; anything it sets shows. A summary model is named as
/// its catalog names it, from `name(provider, model)`.
pub(super) fn rule_notes(rule: &ModelRule, name: impl Fn(&str, &str) -> String) -> Vec<String> {
    let mut notes = Vec::new();
    if let Some(mode) = rule.codemode {
        notes.push(format!("Codemode {}", codemode_label(mode)));
    }
    if let Some(prompts) = &rule.prompts {
        let added = prompts
            .iter()
            .filter(|block| !is_agent(block) && block.on)
            .count();
        notes.push(match added {
            0 => "No model prompts".into(),
            1 => "1 prompt".into(),
            count => format!("{count} prompts"),
        });
        let sent: Vec<_> = model_stack(prompts)
            .into_iter()
            .filter(|block| block.on)
            .collect();
        if !sent
            .iter()
            .any(|block| is_agent(block) && block.part == PromptPart::System)
        {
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
        Some(SummaryModel::Model {
            provider_id,
            model_id,
        }) => notes.push(format!("Summary by {}", name(provider_id, model_id))),
        Some(SummaryModel::ThisModel) => notes.push("Summary by this model".into()),
        None => {}
    }
    if rule.summary_prompt.is_some() {
        notes.push("Own summary prompt".into());
    }
    notes
}

/// A model in the Models list, with what its row says.
pub(super) struct ListedModel {
    pub(super) id: String,
    /// The catalog's name for it, as the mock's rows: "DeepSeek V4.1 Flash".
    pub(super) label: String,
    pub(super) window: u64,
    pub(super) efforts: usize,
}

pub(super) struct ProviderModels {
    pub(super) provider_id: String,
    pub(super) label: &'static str,
    pub(super) models: Vec<ListedModel>,
}

/// The conversation models of every ready account, one group per provider, each model once.
pub(super) fn provider_groups(catalogs: &Catalogs, query: &str) -> Vec<ProviderModels> {
    let mut groups = Vec::new();
    for provider in all_providers() {
        let mut models: Vec<ListedModel> = Vec::new();
        for catalog in catalogs
            .accounts
            .iter()
            .filter(|catalog| catalog.provider_id == provider.id)
        {
            for model in &catalog.models {
                let retired = model
                    .capabilities
                    .lifecycle_status
                    .value()
                    .is_some_and(|status| !status.is_selectable());
                if !model.is_conversation()
                    || retired
                    || !matches_query(query, &model.label, &model.id, provider.label)
                {
                    continue;
                }
                let window = model
                    .capabilities
                    .context_window
                    .value()
                    .copied()
                    .unwrap_or(0);
                let efforts = model
                    .capabilities
                    .reasoning
                    .value()
                    .map_or(0, |reasoning| reasoning.variants.len());
                match models.iter_mut().find(|listed| listed.id == model.id) {
                    Some(listed) => {
                        listed.window = listed.window.max(window);
                        listed.efforts = listed.efforts.max(efforts);
                    }
                    None => models.push(ListedModel {
                        id: model.id.clone(),
                        label: model_name(&model.label, &model.id).to_owned(),
                        window,
                        efforts,
                    }),
                }
            }
        }
        if !models.is_empty() {
            groups.push(ProviderModels {
                provider_id: provider.id.to_owned(),
                label: provider.label,
                models,
            });
        }
    }
    groups
}

/// A model's name: its catalog label, or its id when the label is blank.
pub(super) fn model_name<'a>(label: &'a str, id: &'a str) -> &'a str {
    match label.trim() {
        "" => id,
        label => label,
    }
}

/// A model row's line when its rule sets nothing: "200K context · 3 efforts".
pub(super) fn model_line(model: &ListedModel) -> String {
    let mut parts = Vec::new();
    if model.window > 0 {
        parts.push(format!("{}K context", (model.window + 512) / 1024));
    }
    match model.efforts {
        0 => {}
        1 => parts.push("1 effort".into()),
        count => parts.push(format!("{count} efforts")),
    }
    parts.join(" · ")
}

/// The biggest context window among the rule's models; 0 when none is known.
fn rule_window(key: &RuleKey, catalogs: Option<&Catalogs>) -> u64 {
    let Some(catalogs) = catalogs else {
        return 0;
    };
    catalogs
        .accounts
        .iter()
        .filter(|catalog| match key {
            RuleKey::All => true,
            RuleKey::Provider(provider) | RuleKey::Model { provider, .. } => {
                catalog.provider_id == *provider
            }
        })
        .flat_map(|catalog| catalog.models.iter())
        .filter(|model| match key {
            RuleKey::Model { id, .. } => model.id == *id,
            _ => model.is_conversation(),
        })
        .filter_map(|model| model.capabilities.context_window.value().copied())
        .max()
        .unwrap_or(0)
}

/// The accounts that offer one model.
fn offered_by(key: &RuleKey, catalogs: Option<&Catalogs>) -> String {
    let (RuleKey::Model { id, provider }, Some(catalogs)) = (key, catalogs) else {
        return String::new();
    };
    catalogs
        .accounts
        .iter()
        .filter(|catalog| {
            catalog.provider_id == *provider && catalog.models.iter().any(|model| model.id == *id)
        })
        .map(|catalog| catalogs.account_name(catalog).to_owned())
        .collect::<Vec<_>>()
        .join(", ")
}

/// A model that can write the summary, named by model and provider.
#[derive(Clone)]
struct SummaryChoice {
    provider_id: String,
    model_id: String,
    label: SharedString,
}

fn summary_choices(catalogs: Option<&Catalogs>) -> Vec<SummaryChoice> {
    let mut choices: Vec<SummaryChoice> = Vec::new();
    for catalog in catalogs
        .into_iter()
        .flat_map(|catalogs| catalogs.accounts.iter())
    {
        for model in catalog
            .models
            .iter()
            .filter(|model| model.is_conversation())
        {
            if choices.iter().any(|choice| {
                choice.provider_id == catalog.provider_id && choice.model_id == model.id
            }) {
                continue;
            }
            let name = if model.label.is_empty() {
                &model.id
            } else {
                &model.label
            };
            choices.push(SummaryChoice {
                provider_id: catalog.provider_id.clone(),
                model_id: model.id.clone(),
                label: format!("{name} · {}", provider_label(&catalog.provider_id)).into(),
            });
        }
    }
    choices
}

/// A control the rule can set or leave to the wider rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Field {
    Codemode,
    Prompts,
    ContextLimit,
    CompactAt,
    Compaction,
    SummaryModel,
    SummaryPrompt,
}

impl Field {
    fn id(self) -> &'static str {
        match self {
            Self::Codemode => "rule-follow-codemode",
            Self::Prompts => "rule-follow-prompts",
            Self::ContextLimit => "rule-follow-limit",
            Self::CompactAt => "rule-follow-compact-at",
            Self::Compaction => "rule-follow-compaction",
            Self::SummaryModel => "rule-follow-summary-model",
            Self::SummaryPrompt => "rule-follow-summary-prompt",
        }
    }

    pub(super) fn clear(self, rule: &mut ModelRule) {
        match self {
            Self::Codemode => rule.codemode = None,
            Self::Prompts => rule.prompts = None,
            Self::ContextLimit => rule.context_limit = None,
            Self::CompactAt => rule.compact_at = None,
            Self::Compaction => rule.compaction = None,
            Self::SummaryModel => rule.summary_model = None,
            Self::SummaryPrompt => rule.summary_prompt = None,
        }
    }
}

/// The open rule page.
pub(super) struct RuleDetail {
    pub(super) key: RuleKey,
    title: String,
    subtitle: String,
    pub(super) draft: ModelRule,
    limit: Entity<TextInput>,
    compact_at: Entity<TextInput>,
    menu: bool,
    picker: Option<&'static str>,
    confirm_reset: bool,
    pub(super) failed: bool,
    saved: Option<Task<()>>,
    pending: Option<Task<()>>,
    stack_menu: Option<String>,
    adding: Option<PromptPart>,
    opened: HashSet<String>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

fn limit_text(value: Option<impl ToString>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

impl ModelsPage {
    fn rules(&self) -> Option<&ModelRules> {
        self.configuration
            .as_ref()
            .map(|configuration| &configuration.preferences.model_rules)
    }

    pub(super) fn open_rule(
        &mut self,
        key: RuleKey,
        title: String,
        subtitle: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rules) = self.rules() else {
            self.load_configuration(cx);
            return;
        };
        let draft = key.stored(rules);
        let new_input = |text: String, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut input = TextInput::new(cx, "", false, false)
                    .faint_placeholder()
                    .tab_stop();
                input.set_text(&text, cx);
                input
            })
        };
        let limit = new_input(limit_text(draft.context_limit), cx);
        let compact_at = new_input(limit_text(draft.compact_at), cx);
        let mut subscriptions = Vec::new();
        for input in [&limit, &compact_at] {
            let typed = cx.subscribe(input, |page: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Changed) {
                    page.limits_typed(cx);
                }
            });
            let focus = input.focus_handle(cx);
            let left = cx.on_blur(&focus, window, |page, _, cx| {
                if page
                    .rule
                    .as_ref()
                    .is_some_and(|rule| rule.pending.is_some())
                {
                    page.save_rule(cx);
                }
            });
            subscriptions.extend([typed, left]);
        }
        self.trail.update(cx, |trail, cx| {
            if trail.on(Page::Models).next().is_some() {
                trail.rename(Page::Models, title.clone(), cx);
            } else {
                trail.open(Page::Models, title.clone(), cx);
            }
        });
        self.rule = Some(RuleDetail {
            key,
            title,
            subtitle,
            draft,
            limit,
            compact_at,
            menu: false,
            picker: None,
            confirm_reset: false,
            failed: false,
            saved: None,
            pending: None,
            stack_menu: None,
            adding: None,
            opened: HashSet::new(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        });
        self.place_holders(cx);
        self.load_library(cx);
        cx.notify();
    }

    fn load_library(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        layout::run(
            cx,
            async move { connection.list_prompts().await.map_err(|_| String::new()) },
            |page, result, cx| {
                if let Ok(view) = result {
                    page.library = Some(view.prompts);
                }
                cx.notify();
            },
        );
    }

    /// The limits show the wider rule's value until one is typed.
    fn place_holders(&mut self, cx: &mut Context<Self>) {
        let Some(rules) = self.rules() else {
            return;
        };
        let Some(detail) = &self.rule else {
            return;
        };
        let inherited = detail.key.inherited(rules);
        let window = rule_window(&detail.key, self.catalogs.as_ref());
        let limit = match inherited.context_limit {
            Some(limit) => limit.to_string(),
            None if matches!(detail.key, RuleKey::Model { .. }) && window > 0 => window.to_string(),
            None => "Full".into(),
        };
        let compact_at = inherited.compact_at().to_string();
        let (limit_input, compact_input) = (detail.limit.clone(), detail.compact_at.clone());
        limit_input.update(cx, |input, cx| input.set_placeholder(limit, cx));
        compact_input.update(cx, |input, cx| input.set_placeholder(compact_at, cx));
    }

    /// The page follows a change saved elsewhere unless a change of its own is on the way.
    pub(super) fn adopt_rule(&mut self, cx: &mut Context<Self>) {
        let Some(rules) = self.rules() else {
            return;
        };
        let Some(detail) = &self.rule else {
            return;
        };
        if self.saving || self.queued || detail.pending.is_some() || detail.failed {
            return;
        }
        let stored = detail.key.stored(rules);
        let (limit, compact_at) = (detail.limit.clone(), detail.compact_at.clone());
        let typed =
            |input: &Entity<TextInput>, cx: &Context<Self>| input.read(cx).text().trim().to_owned();
        if typed(&limit, cx) != limit_text(stored.context_limit) {
            let text = limit_text(stored.context_limit);
            limit.update(cx, |input, cx| input.set_text(&text, cx));
        }
        if typed(&compact_at, cx) != limit_text(stored.compact_at) {
            let text = limit_text(stored.compact_at);
            compact_at.update(cx, |input, cx| input.set_text(&text, cx));
        }
        if let Some(detail) = &mut self.rule {
            detail.draft = stored;
        }
        self.place_holders(cx);
    }

    fn limits_typed(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.rule else {
            return;
        };
        detail.pending = Some(cx.spawn(async move |page, cx| {
            cx.background_executor().timer(AUTOSAVE).await;
            let _ = page.update(cx, |page, cx| page.save_rule(cx));
        }));
        cx.notify();
    }

    /// The typed limits' problem, if they can't be saved.
    fn limits_problem(&self, detail: &RuleDetail, cx: &gpui::App) -> Option<String> {
        let window = rule_window(&detail.key, self.catalogs.as_ref());
        let one = matches!(detail.key, RuleKey::Model { .. });
        parse_limit(detail.limit.read(cx).text(), window, one)
            .and(parse_compact_at(detail.compact_at.read(cx).text()))
            .err()
    }

    /// The draft with the typed limits; a limit that can't be saved keeps its saved value.
    fn next_rule(&self, detail: &RuleDetail, rules: &ModelRules, cx: &gpui::App) -> ModelRule {
        let stored = detail.key.stored(rules);
        let window = rule_window(&detail.key, self.catalogs.as_ref());
        let one = matches!(detail.key, RuleKey::Model { .. });
        let mut next = detail.draft.clone();
        next.context_limit =
            parse_limit(detail.limit.read(cx).text(), window, one).unwrap_or(stored.context_limit);
        next.compact_at =
            parse_compact_at(detail.compact_at.read(cx).text()).unwrap_or(stored.compact_at);
        next
    }

    fn change_rule(&mut self, change: impl FnOnce(&mut ModelRule), cx: &mut Context<Self>) {
        if let Some(detail) = &mut self.rule {
            change(&mut detail.draft);
            detail.menu = false;
            detail.picker = None;
            detail.stack_menu = None;
            detail.adding = None;
        }
        self.save_rule(cx);
    }

    pub(super) fn save_rule(&mut self, cx: &mut Context<Self>) {
        let Some(mut configuration) = self.configuration.clone() else {
            return;
        };
        let Some(detail) = &self.rule else {
            return;
        };
        let rules = &mut configuration.preferences.model_rules;
        let next = self.next_rule(detail, rules, cx);
        let key = detail.key.clone();
        if let Some(detail) = &mut self.rule {
            detail.pending = None;
            detail.draft.context_limit = next.context_limit;
            detail.draft.compact_at = next.compact_at;
        }
        if self.saving {
            self.queued = true;
            cx.notify();
            return;
        }
        if key.stored(rules) == next {
            cx.notify();
            return;
        }
        key.put(rules, next);
        self.saving = true;
        let connection = self.session.connection.clone();
        layout::run(
            cx,
            async move {
                if super::capture_settings_failures() {
                    return Err(String::new());
                }
                connection
                    .save_configuration(configuration)
                    .await
                    .map_err(|_| String::new())
            },
            Self::finish_save,
        );
        cx.notify();
    }

    pub(super) fn finish_save(
        &mut self,
        result: Result<Configuration, String>,
        cx: &mut Context<Self>,
    ) {
        self.saving = false;
        match result {
            Ok(configuration) => {
                self.configuration = Some(configuration);
                if let Some(detail) = &mut self.rule {
                    detail.failed = false;
                }
                if std::mem::take(&mut self.queued) {
                    self.save_rule(cx);
                } else {
                    self.show_saved(cx);
                }
            }
            Err(_) => {
                self.queued = false;
                if let Some(detail) = &mut self.rule {
                    detail.failed = true;
                }
                crate::toast::show("Couldn't save these settings", cx);
                self.configuration_pending = true;
            }
        }
        if !self.saving && std::mem::take(&mut self.configuration_pending) {
            self.load_configuration(cx);
        }
        cx.notify();
    }

    fn show_saved(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.rule else {
            return;
        };
        detail.saved = Some(cx.spawn(async move |page, cx| {
            cx.background_executor().timer(SAVED_FOR).await;
            let _ = page.update(cx, |page, cx| {
                if let Some(detail) = &mut page.rule {
                    detail.saved = None;
                    cx.notify();
                }
            });
        }));
    }

    fn follow(&mut self, field: Field, cx: &mut Context<Self>) {
        let input = self.rule.as_ref().and_then(|detail| match field {
            Field::ContextLimit => Some(detail.limit.clone()),
            Field::CompactAt => Some(detail.compact_at.clone()),
            _ => None,
        });
        if let Some(input) = input {
            input.update(cx, |input, cx| input.set_text("", cx));
        }
        self.change_rule(|rule| field.clear(rule), cx);
    }

    fn reset_rule(&mut self, cx: &mut Context<Self>) {
        let inputs = self
            .rule
            .as_ref()
            .map(|detail| [detail.limit.clone(), detail.compact_at.clone()]);
        for input in inputs.into_iter().flatten() {
            input.update(cx, |input, cx| input.set_text("", cx));
        }
        if let Some(detail) = &mut self.rule {
            detail.confirm_reset = false;
        }
        self.change_rule(|rule| *rule = ModelRule::default(), cx);
    }

    fn set_stack(&mut self, stack: Vec<ModelPromptBlock>, cx: &mut Context<Self>) {
        self.change_rule(|rule| rule.prompts = Some(stack), cx);
    }

    /// The stack as it shows: the rule's own, or the one it follows.
    fn shown_stack(&self, detail: &RuleDetail) -> Vec<ModelPromptBlock> {
        let inherited = self
            .rules()
            .map(|rules| detail.key.inherited(rules))
            .unwrap_or_default();
        let blocks = detail.draft.prompts.as_ref().or(inherited.prompts.as_ref());
        model_stack(blocks.map_or(&[][..], Vec::as_slice))
    }

    fn edit_stack(
        &mut self,
        change: impl FnOnce(Vec<ModelPromptBlock>) -> Vec<ModelPromptBlock>,
        cx: &mut Context<Self>,
    ) {
        let Some(detail) = &self.rule else {
            return;
        };
        let stack = change(self.shown_stack(detail));
        self.set_stack(stack, cx);
    }

    fn add_prompt(&mut self, part: PromptPart, prompt_id: String, cx: &mut Context<Self>) {
        self.edit_stack(
            |stack| {
                let id = fresh_id("model-prompt");
                let count = stack.iter().filter(|block| block.part == part).count();
                let mut next = stack;
                next.push(ModelPromptBlock {
                    id: id.clone(),
                    part,
                    on: true,
                    source: ModelPromptSource::Prompt { prompt_id },
                });
                moved(&next, &id, part, count)
            },
            cx,
        );
    }

    fn open_in_library(&mut self, prompt_id: String, cx: &mut Context<Self>) {
        self.flush_rule(cx);
        cx.emit(OpenPrompt(prompt_id));
    }

    /// Saves typing that is still waiting.
    pub(super) fn flush_rule(&mut self, cx: &mut Context<Self>) {
        if self
            .rule
            .as_ref()
            .is_some_and(|rule| rule.pending.is_some())
        {
            self.save_rule(cx);
        }
    }

    /// Closes the rule page, saving what is still waiting.
    pub(super) fn close_rule(&mut self, cx: &mut Context<Self>) {
        self.flush_rule(cx);
        if self.rule.take().is_some() {
            self.trail
                .update(cx, |trail, cx| trail.close(Page::Models, cx));
        }
        cx.notify();
    }

    /// Escape closes the open dialog or menu before the page.
    pub(super) fn dismiss_rule_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(detail) = &mut self.rule else {
            return false;
        };
        let open = detail.confirm_reset
            || detail.menu
            || detail.picker.is_some()
            || detail.stack_menu.is_some()
            || detail.adding.is_some();
        detail.confirm_reset = false;
        detail.menu = false;
        detail.picker = None;
        detail.stack_menu = None;
        detail.adding = None;
        if open {
            cx.notify();
        }
        open
    }

    fn library_prompt(&self, id: &str) -> Option<&LibraryPrompt> {
        self.library
            .as_ref()
            .and_then(|library| library.iter().find(|prompt| prompt.id == id))
    }
}

/// The rule page's parts.
impl ModelsPage {
    pub(super) fn rule_page(
        &self,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (Some(detail), Some(rules)) = (&self.rule, self.rules()) else {
            return div().into_any_element();
        };
        let inherited = detail.key.inherited(rules);
        let offered = offered_by(&detail.key, self.catalogs.as_ref());
        let available = (!offered.is_empty()).then(|| {
            group(
                "Available on",
                card(theme).child(
                    row(theme, true)
                        .child(row_icon(icons::KIT_KEY, theme))
                        .child(row_text(offered, "", theme)),
                ),
            )
        });
        let tools = group(
            "Tools",
            card(theme).child(self.codemode_row(detail, &inherited, theme, cx)),
        );
        let body = div()
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(self.rule_hero(detail, rules, theme, cx))
            .children(available)
            .child(tools)
            .child(self.prompts_section(detail, theme, cx))
            .child(self.context_section(detail, &inherited, theme, cx));
        let page = detail::view(body, None, theme)
            .id("model-rule")
            .track_focus(&detail.focus);
        let dialog = detail
            .confirm_reset
            .then(|| self.reset_dialog(detail, theme, window, cx));
        div()
            .size_full()
            .child(page)
            .children(dialog)
            .into_any_element()
    }

    fn rule_hero(
        &self,
        detail: &RuleDetail,
        rules: &ModelRules,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let provider = detail.key.provider();
        let mark = if provider.is_empty() {
            icons::icon(icons::KIT_LAYERS, px(20.), theme.secondary).into_any_element()
        } else {
            super::providers::logo(provider, theme).into_any_element()
        };
        let lead = div()
            .size(px(40.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(10.))
            .bg(theme.raised)
            .child(mark);
        let name = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(px(20.))
                    .line_height(px(28.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(detail.title.clone()),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .text_color(theme.muted)
                    .child(detail.subtitle.clone()),
            );
        let mut end = Vec::new();
        if detail.saved.is_some() {
            end.push(detail::saved_tick(theme).into_any_element());
        }
        let sets_something = self.next_rule(detail, rules, cx) != ModelRule::default();
        if sets_something {
            end.push(self.rule_menu(detail, theme, cx));
        }
        detail::hero(Some(lead.into_any_element()), name, end)
    }

    fn rule_menu(&self, detail: &RuleDetail, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let more = icon_button("rule-menu", icons::MORE, "", theme)
            .border_color(gpui::transparent_black())
            .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                if let Some(detail) = &mut page.rule {
                    detail.menu = !detail.menu;
                    cx.notify();
                }
            }));
        let label = if detail.key == RuleKey::All {
            "Reset to Kanto defaults"
        } else {
            "Reset to default"
        };
        let menu = detail.menu.then(|| {
            crate::dropdown::surface(theme)
                .min_w(px(200.))
                .child(
                    crate::dropdown::row("rule-reset", theme)
                        .child(crate::dropdown::row_icon(icons::KIT_REFRESH, theme))
                        .child(crate::dropdown::label(label, None, theme))
                        .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                            if let Some(detail) = &mut page.rule {
                                detail.menu = false;
                                detail.confirm_reset = true;
                                cx.notify();
                            }
                        })),
                )
                .into_any_element()
        });
        crate::dropdown::floating(
            more,
            menu,
            crate::dropdown::Placement::Below { end: true },
            px(4.),
            cx.listener(|page, _, _, cx| {
                if let Some(detail) = &mut page.rule {
                    detail.menu = false;
                    cx.notify();
                }
            }),
        )
    }

    fn reset_dialog(
        &self,
        detail: &RuleDetail,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (title, words) = if detail.key == RuleKey::All {
            (
                "Reset to Kanto defaults?".to_owned(),
                "Every setting here goes back to Kanto's.".to_owned(),
            )
        } else {
            (
                format!("Reset {}?", detail.title),
                format!(
                    "Everything set here goes. It follows {} again.",
                    detail.key.wider()
                ),
            )
        };
        let buttons = layout::footer()
            .child(
                layout::ghost_button("rule-reset-cancel", "Cancel", theme).on_click(cx.listener(
                    |page, _: &ClickEvent, _, cx| {
                        page.dismiss_rule_dialog(cx);
                    },
                )),
            )
            .child(
                layout::danger_button("rule-reset-confirm", "Reset", theme)
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.reset_rule(cx))),
            );
        modal::render(
            &title,
            layout::note(words, theme).text_size(px(TEXT_BASE)),
            buttons,
            theme,
            window,
            cx,
            |page, cx| {
                page.dismiss_rule_dialog(cx);
            },
        )
    }

    /// The button that makes a set control follow the wider rule again.
    fn follow_button(
        &self,
        detail: &RuleDetail,
        field: Field,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let draft = &detail.draft;
        let set = match field {
            Field::Codemode => draft.codemode.is_some(),
            Field::Prompts => draft.prompts.is_some(),
            Field::ContextLimit => !detail.limit.read(cx).text().trim().is_empty(),
            Field::CompactAt => !detail.compact_at.read(cx).text().trim().is_empty(),
            Field::Compaction => draft.compaction.is_some(),
            Field::SummaryModel => draft.summary_model.is_some(),
            Field::SummaryPrompt => draft.summary_prompt.is_some(),
        };
        let label: SharedString = follow_label(&detail.key.wider()).into();
        (detail.key != RuleKey::All && set).then(|| {
            icon_button(field.id(), icons::KIT_REFRESH, "", theme)
                .border_color(gpui::transparent_black())
                .tooltip(move |_, cx| cx.new(|_| FollowTip(label.clone())).into())
                .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| page.follow(field, cx)))
                .into_any_element()
        })
    }

    fn codemode_row(
        &self,
        detail: &RuleDetail,
        inherited: &ModelRule,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let mode = detail.draft.codemode.unwrap_or(inherited.codemode());
        let mut choices = segments(theme);
        for (index, value) in [Codemode::Off, Codemode::On, Codemode::Only]
            .into_iter()
            .enumerate()
        {
            choices = choices.child(
                segment(
                    ("rule-codemode", index),
                    codemode_label(value),
                    mode == value,
                    theme,
                )
                .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                    page.change_rule(|rule| rule.codemode = Some(value), cx)
                })),
            );
        }
        row(theme, true)
            .child(row_icon(icons::KIT_CODE, theme))
            .child(row_text("Codemode", codemode_meta(mode), theme))
            .children(self.follow_button(detail, Field::Codemode, theme, cx))
            .child(choices)
    }

    fn context_section(
        &self,
        detail: &RuleDetail,
        inherited: &ModelRule,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let wide = detail.key == RuleKey::All;
        let provider = detail.key.provider();
        let can_server = wide || compacts_on_server(provider);
        let method = detail.draft.compaction.unwrap_or(inherited.compaction());
        let on_server = !wide && method == CompactionMode::Provider && can_server;
        let suffix = |input: Entity<TextInput>, unit: &'static str| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .child(input_at(input, theme, CONTROL_NARROW))
                .child(layout::note(unit, theme))
        };
        let mut rows = card(theme)
            .child(
                row(theme, false)
                    .child(row_icon(icons::KIT_DATABASE, theme))
                    .child(row_text("Context limit", "", theme))
                    .child(suffix(detail.limit.clone(), "tokens"))
                    .children(self.follow_button(detail, Field::ContextLimit, theme, cx)),
            )
            .child(
                row(theme, false)
                    .child(row_icon(icons::KIT_LAYERS, theme))
                    .child(row_text("Compact at", "", theme))
                    .child(suffix(detail.compact_at.clone(), "%"))
                    .children(self.follow_button(detail, Field::CompactAt, theme, cx)),
            );
        if can_server {
            let meta = match method {
                CompactionMode::Kanto => {
                    "Kanto writes a summary with the model and prompt below".to_owned()
                }
                CompactionMode::Provider if wide => {
                    "OpenAI compacts on its server; Kanto does it for the rest".to_owned()
                }
                CompactionMode::Provider => {
                    format!("{} compacts on its server", provider_label(provider))
                }
            };
            let mut choices = segments(theme);
            for (index, (value, label)) in [
                (CompactionMode::Kanto, "Kanto"),
                (CompactionMode::Provider, "Provider"),
            ]
            .into_iter()
            .enumerate()
            {
                choices = choices.child(
                    segment(("rule-compaction", index), label, method == value, theme).on_click(
                        cx.listener(move |page, _: &ClickEvent, _, cx| {
                            page.change_rule(|rule| rule.compaction = Some(value), cx)
                        }),
                    ),
                );
            }
            rows = rows.child(
                row(theme, on_server)
                    .child(row_icon(icons::KIT_MINIMIZE, theme))
                    .child(row_text("Compacted by", meta, theme))
                    .children(self.follow_button(detail, Field::Compaction, theme, cx))
                    .child(choices),
            );
        }
        if !on_server {
            rows = rows
                .child(self.summary_model_row(detail, inherited, theme, cx))
                .child(self.summary_prompt_row(detail, inherited, theme, cx));
        }
        let problem = self
            .limits_problem(detail, cx)
            .map(|problem| alert(problem, theme));
        group(
            "Context",
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(rows)
                .children(problem),
        )
    }

    fn toggle_picker(&mut self, name: &'static str, open: bool, cx: &mut Context<Self>) {
        if let Some(detail) = &mut self.rule {
            detail.picker = open.then_some(name);
            cx.notify();
        }
    }

    fn summary_model_row(
        &self,
        detail: &RuleDetail,
        inherited: &ModelRule,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let choices = summary_choices(self.catalogs.as_ref());
        let mut labels: Vec<SharedString> = vec!["This model".into()];
        labels.extend(choices.iter().map(|choice| choice.label.clone()));
        let current = detail
            .draft
            .summary_model
            .as_ref()
            .or(inherited.summary_model.as_ref());
        let mut selected = match current {
            None | Some(SummaryModel::ThisModel) => Some(0),
            Some(SummaryModel::Model {
                provider_id,
                model_id,
            }) => choices
                .iter()
                .position(|choice| {
                    choice.provider_id == *provider_id && choice.model_id == *model_id
                })
                .map(|index| index + 1),
        };
        let mut unavailable = None;
        if let (None, Some(SummaryModel::Model { model_id, .. })) = (selected, current) {
            selected = Some(labels.len());
            unavailable = selected;
            labels.push(format!("{model_id} · not available").into());
        }
        let picker = select_with_hint(
            "rule-summary-model",
            CONTROL,
            &labels,
            selected,
            detail.picker == Some("summary-model"),
            false,
            "This model",
            unavailable,
            SelectMenu::Floating,
            theme,
            cx,
            |page, open, cx| page.toggle_picker("summary-model", open, cx),
            move |page, index, cx| {
                if unavailable == Some(index) {
                    return;
                }
                let pick = match index.checked_sub(1).and_then(|at| choices.get(at)) {
                    None => SummaryModel::ThisModel,
                    Some(choice) => SummaryModel::Model {
                        provider_id: choice.provider_id.clone(),
                        model_id: choice.model_id.clone(),
                    },
                };
                page.change_rule(|rule| rule.summary_model = Some(pick), cx);
            },
        );
        row(theme, false)
            .child(row_icon(icons::KIT_BRAIN, theme))
            .child(row_text(
                "Summary model",
                "Writes the summary when a chat compacts",
                theme,
            ))
            .children(self.follow_button(detail, Field::SummaryModel, theme, cx))
            .child(picker)
    }

    fn summary_prompt_row(
        &self,
        detail: &RuleDetail,
        inherited: &ModelRule,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut prompts: Vec<&LibraryPrompt> = self.library.iter().flatten().collect();
        prompts.sort_by_key(|prompt| prompt.name.to_lowercase());
        let labels: Vec<SharedString> = prompts
            .iter()
            .map(|prompt| prompt.name.clone().into())
            .collect();
        let ids: Vec<String> = prompts.iter().map(|prompt| prompt.id.clone()).collect();
        let current = detail
            .draft
            .summary_prompt
            .clone()
            .or_else(|| inherited.summary_prompt.clone())
            .unwrap_or_default();
        let selected = ids.iter().position(|id| *id == current);
        let meta = self
            .library_prompt(&current)
            .map(|prompt| first_line(&prompt.body))
            .filter(|line| !line.is_empty())
            .unwrap_or_else(|| "What the summary keeps".into());
        let picker = select_with_hint(
            "rule-summary-prompt",
            CONTROL,
            &labels,
            selected,
            detail.picker == Some("summary-prompt"),
            false,
            "Choose a prompt",
            None,
            SelectMenu::Floating,
            theme,
            cx,
            |page, open, cx| page.toggle_picker("summary-prompt", open, cx),
            move |page, index, cx| {
                if let Some(id) = ids.get(index).cloned() {
                    page.change_rule(|rule| rule.summary_prompt = Some(id), cx);
                }
            },
        );
        let edit = selected.is_some().then(|| {
            icon_button("rule-summary-prompt-edit", icons::LU_PENCIL, "", theme)
                .border_color(gpui::transparent_black())
                .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                    page.open_in_library(current.clone(), cx)
                }))
        });
        row(theme, true)
            .child(row_icon(icons::KIT_PROMPT, theme))
            .child(row_text("Summary prompt", meta, theme))
            .children(self.follow_button(detail, Field::SummaryPrompt, theme, cx))
            .child(picker)
            .children(edit)
    }
}

/// The model's prompt stack: the agent's own parts and the library prompts around them.
impl ModelsPage {
    fn prompts_section(&self, detail: &RuleDetail, theme: Theme, cx: &mut Context<Self>) -> Div {
        let stack = self.shown_stack(detail);
        let mut lines = div().flex().flex_col();
        for part in PARTS {
            lines = lines.child(self.stack_head(part, theme, cx));
            let blocks: Vec<&ModelPromptBlock> =
                stack.iter().filter(|block| block.part == part).collect();
            let mut part_card = div()
                .border_1()
                .border_color(theme.line)
                .rounded(px(12.))
                .bg(theme.panel)
                .overflow_hidden();
            for (index, block) in blocks.iter().enumerate() {
                part_card = part_card.child(self.stack_row(detail, block, index, theme, cx));
            }
            let add = self.stack_add(detail, &stack, part, blocks.len(), theme, cx);
            lines = lines.child(part_card.child(add));
        }
        titled(
            "Prompts",
            self.follow_button(detail, Field::Prompts, theme, cx),
            lines,
        )
    }

    fn stack_head(&self, part: PromptPart, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let (title, meaning) = match part {
            PromptPart::System => ("System prompt", "Sent once, at the start"),
            PromptPart::Reminder => (
                "Reminder prompt",
                "Sent every few turns, as each agent sets",
            ),
        };
        div()
            .id(("rule-stack-head", part as usize))
            .when(part == PromptPart::Reminder, |head| head.pt(px(16.)))
            .mb(px(6.))
            .min_h(px(30.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .text_size(px(12.5))
            .text_color(theme.muted)
            .child(div().font_weight(FontWeight::MEDIUM).child(title))
            .child(meaning)
            .on_drop(cx.listener(move |page, dragged: &DraggedBlock, _, cx| {
                let id = dragged.id.clone();
                page.edit_stack(|stack| moved(&stack, &id, part, 0), cx)
            }))
            .into_any_element()
    }

    /// A block's title, the line under it, and its words when opened.
    fn block_view(&self, block: &ModelPromptBlock) -> (String, String, String) {
        match (&block.source, block.part) {
            (ModelPromptSource::Agent, PromptPart::System) => (
                "Agent's system prompt".into(),
                "Set on each agent's page".into(),
                "What each agent's page puts in its system prompt: its own text, its library \
                 prompts and the prompts every agent gets. Switched off, none of that is sent, \
                 only the prompts here. The project's AGENTS.md and memory still go."
                    .into(),
            ),
            (ModelPromptSource::Agent, PromptPart::Reminder) => (
                "Agent's reminder prompt".into(),
                "Set on each agent's page".into(),
                "What each agent's page puts in its reminder prompt, on the turns it sets. \
                 Switched off, none of that is sent, only the prompts here."
                    .into(),
            ),
            (ModelPromptSource::Prompt { prompt_id }, _) => match self.library_prompt(prompt_id) {
                Some(prompt) => {
                    let line = first_line(&prompt.body);
                    let line = if line.is_empty() {
                        "Nothing written yet".into()
                    } else {
                        line
                    };
                    (prompt.name.clone(), line, prompt.body.clone())
                }
                None => ("Removed prompt".into(), String::new(), String::new()),
            },
        }
    }

    fn stack_row(
        &self,
        detail: &RuleDetail,
        block: &ModelPromptBlock,
        index: usize,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (title, meta, body) = self.block_view(block);
        let id = block.id.clone();
        let part = block.part;
        let open = detail.opened.contains(&id);
        let group_name = SharedString::from(format!("rule-block-{id}"));
        let fade = if block.on { 1. } else { 0.5 };
        let grip = div()
            .id(SharedString::from(format!("rule-grip-{id}")))
            .absolute()
            .left(px(8.))
            .top_0()
            .bottom_0()
            .w(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .opacity(0.)
            .group_hover(group_name.clone(), |style| style.opacity(1.))
            .cursor_grab()
            .child(icons::icon(icons::KIT_GRIP, px(12.), theme.muted))
            .on_drag(
                DraggedBlock {
                    id: id.clone(),
                    title: title.clone().into(),
                    theme,
                },
                |block, _, _, cx| cx.new(|_| block.clone()),
            );
        let toggle = {
            let id = id.clone();
            cx.listener(move |page: &mut Self, _: &ClickEvent, _, cx| {
                if let Some(detail) = &mut page.rule {
                    if !detail.opened.remove(&id) {
                        detail.opened.insert(id.clone());
                    }
                    cx.notify();
                }
            })
        };
        let more = {
            let id = id.clone();
            icon_button(
                SharedString::from(format!("rule-block-more-{id}")),
                icons::MORE,
                "",
                theme,
            )
            .border_color(gpui::transparent_black())
            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                if let Some(detail) = &mut page.rule {
                    detail.stack_menu = if detail.stack_menu.as_deref() == Some(id.as_str()) {
                        None
                    } else {
                        Some(id.clone())
                    };
                    detail.adding = None;
                    cx.notify();
                }
            }))
        };
        let menu = (detail.stack_menu.as_deref() == Some(id.as_str()))
            .then(|| self.block_menu(block, &title, theme, cx));
        let on = block.on;
        let line = div()
            .id(SharedString::from(format!("rule-block-row-{id}")))
            .group(group_name)
            .relative()
            .min_h(px(56.))
            .pl(px(32.))
            .pr(px(12.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.))
            .hover(move |style| style.bg(theme.hover))
            .child(grip)
            .child(
                div()
                    .id(SharedString::from(format!("rule-block-open-{id}")))
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .opacity(fade)
                    .child(row_text(title, meta, theme))
                    .on_click(toggle),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .child({
                        let id = id.clone();
                        switch(SharedString::from(format!("rule-block-on-{id}")), on, theme)
                            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                let id = id.clone();
                                page.edit_stack(
                                    |mut stack| {
                                        for block in stack.iter_mut().filter(|b| b.id == id) {
                                            block.on = !on;
                                        }
                                        stack
                                    },
                                    cx,
                                )
                            }))
                    })
                    .child(crate::dropdown::floating(
                        more,
                        menu,
                        crate::dropdown::Placement::Below { end: true },
                        px(4.),
                        cx.listener(|page, _, _, cx| {
                            if let Some(detail) = &mut page.rule {
                                detail.stack_menu = None;
                                cx.notify();
                            }
                        }),
                    )),
            );
        let opened = open.then(|| self.block_body(block, body, theme, cx));
        div()
            .id(SharedString::from(format!("rule-block-{id}")))
            .when(index > 0, |row| row.border_t_1().border_color(theme.line))
            .drag_over::<DraggedBlock>(move |style, _, _, _| {
                style.border_t_2().border_color(theme.accent)
            })
            .on_drop(cx.listener(move |page, dragged: &DraggedBlock, _, cx| {
                let id = dragged.id.clone();
                page.edit_stack(|stack| moved(&stack, &id, part, index), cx)
            }))
            .child(line)
            .children(opened)
            .into_any_element()
    }

    fn block_body(
        &self,
        block: &ModelPromptBlock,
        body: String,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let content = match &block.source {
            ModelPromptSource::Agent => layout::note(body, theme)
                .text_size(px(TEXT_BASE))
                .into_any_element(),
            ModelPromptSource::Prompt { prompt_id } => {
                let words = if body.trim().is_empty() {
                    layout::note("Nothing here yet.", theme)
                        .py(px(8.))
                        .text_size(px(TEXT_BASE))
                } else {
                    read_only(&body, theme)
                };
                let prompt_id = prompt_id.clone();
                let link = text_link(
                    format!("rule-block-library-{}", block.id),
                    "Edit in library",
                    theme,
                )
                .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                    page.open_in_library(prompt_id.clone(), cx)
                }));
                div()
                    .child(words)
                    .child(block_foot(
                        "Linked: edits in the library show up everywhere it's used.".into(),
                        Some(link),
                        theme,
                    ))
                    .into_any_element()
            }
        };
        div()
            .pl(px(32.))
            .pr(px(12.))
            .pb(px(12.))
            .child(content)
            .into_any_element()
    }

    /// A block's menu: Send as for library prompts, then its actions.
    fn block_menu(
        &self,
        block: &ModelPromptBlock,
        title: &str,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = block.id.clone();
        let mut menu = crate::dropdown::surface(theme).w(px(240.)).child(
            div()
                .px(px(8.))
                .pt(px(4.))
                .truncate()
                .text_size(px(TEXT_BASE))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(title.to_owned()),
        );
        match &block.source {
            ModelPromptSource::Agent => {
                menu = menu.child(menu_line(theme)).child(
                    menu_action(
                        format!("rule-block-agents-{id}"),
                        icons::KIT_EXTERNAL,
                        "Open agents",
                        false,
                        theme,
                    )
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                        page.flush_rule(cx);
                        cx.emit(OpenAgents);
                    })),
                );
            }
            ModelPromptSource::Prompt { prompt_id } => {
                let mut send = segments(theme).mx(px(8.));
                for (part, label) in [
                    (PromptPart::System, "System prompt"),
                    (PromptPart::Reminder, "Reminder"),
                ] {
                    let id = id.clone();
                    let key = format!("rule-block-send-{}-{id}", part as usize);
                    send = send.child(
                        segment(SharedString::from(key), label, block.part == part, theme)
                            .flex_1()
                            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                let id = id.clone();
                                page.edit_stack(|stack| send_as(&stack, &id, part), cx)
                            })),
                    );
                }
                let prompt_id = prompt_id.clone();
                menu = menu
                    .child(menu_label("Send as", theme))
                    .child(send)
                    .child(menu_line(theme))
                    .child(
                        menu_action(
                            format!("rule-block-edit-{id}"),
                            icons::LU_PENCIL,
                            "Edit in library",
                            false,
                            theme,
                        )
                        .on_click(cx.listener(
                            move |page, _: &ClickEvent, _, cx| {
                                page.open_in_library(prompt_id.clone(), cx)
                            },
                        )),
                    )
                    .child(menu_line(theme))
                    .child(
                        menu_action(
                            format!("rule-block-remove-{id}"),
                            icons::KIT_TRASH,
                            "Remove",
                            true,
                            theme,
                        )
                        .on_click(cx.listener(
                            move |page, _: &ClickEvent, _, cx| {
                                let id = id.clone();
                                page.edit_stack(
                                    |stack| stack.into_iter().filter(|b| b.id != id).collect(),
                                    cx,
                                )
                            },
                        )),
                    );
            }
        }
        menu.into_any_element()
    }

    /// "Add prompt" under a part: the library, less what the part has and what every agent
    /// already gets there.
    fn stack_add(
        &self,
        detail: &RuleDetail,
        stack: &[ModelPromptBlock],
        part: PromptPart,
        count: usize,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let trigger = div()
            .id(("rule-stack-add", part as usize))
            .w_full()
            .min_h(px(44.))
            .pl(px(32.))
            .pr(px(12.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .text_size(px(TEXT_BASE))
            .text_color(theme.secondary)
            .cursor_pointer()
            .hover(move |style| style.bg(theme.hover).text_color(theme.text))
            .child(icons::icon(icons::KIT_PLUS, px(14.), theme.secondary))
            .child("Add prompt")
            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                if let Some(detail) = &mut page.rule {
                    detail.adding = if detail.adding == Some(part) {
                        None
                    } else {
                        Some(part)
                    };
                    detail.stack_menu = None;
                    cx.notify();
                }
            }));
        let menu = (detail.adding == Some(part)).then(|| {
            let mut addable: Vec<&LibraryPrompt> = self
                .library
                .iter()
                .flatten()
                .filter(|prompt| {
                    !prompt.everyone.contains(&kind(part)) && !holds(stack, part, &prompt.id)
                })
                .collect();
            addable.sort_by_key(|prompt| prompt.name.to_lowercase());
            let mut list = crate::dropdown::surface(theme)
                .min_w(px(220.))
                .max_h(px(280.))
                .id(("rule-stack-addable", part as usize))
                .overflow_y_scroll();
            if addable.is_empty() {
                list = list.child(
                    crate::dropdown::item(theme)
                        .text_color(theme.muted)
                        .child("Every library prompt is in here"),
                );
            }
            for prompt in addable {
                let prompt_id = prompt.id.clone();
                let key = format!("rule-stack-pick-{}-{prompt_id}", part as usize);
                list = list.child(
                    crate::dropdown::row(SharedString::from(key), theme)
                        .child(crate::dropdown::label(prompt.name.clone(), None, theme))
                        .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                            page.add_prompt(part, prompt_id.clone(), cx)
                        })),
                );
            }
            list.into_any_element()
        });
        div()
            .id(("rule-stack-adds", part as usize))
            .when(count > 0, |adds| adds.border_t_1().border_color(theme.line))
            .drag_over::<DraggedBlock>(move |style, _, _, _| {
                style.border_t_2().border_color(theme.accent)
            })
            .on_drop(cx.listener(move |page, dragged: &DraggedBlock, _, cx| {
                let id = dragged.id.clone();
                page.edit_stack(|stack| moved(&stack, &id, part, count), cx)
            }))
            .child(crate::dropdown::floating(
                trigger,
                menu,
                crate::dropdown::Placement::Below { end: false },
                px(4.),
                cx.listener(|page, _, _, cx| {
                    if let Some(detail) = &mut page.rule {
                        detail.adding = None;
                        cx.notify();
                    }
                }),
            ))
            .into_any_element()
    }
}

/// The follow button's name, shown on hover.
struct FollowTip(SharedString);

impl gpui::Render for FollowTip {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        crate::tooltip::body(self.0.clone(), window)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt(id: &str, part: PromptPart) -> ModelPromptBlock {
        ModelPromptBlock {
            id: id.into(),
            part,
            on: true,
            source: ModelPromptSource::Prompt {
                prompt_id: id.into(),
            },
        }
    }

    fn ids(blocks: &[ModelPromptBlock]) -> Vec<&str> {
        blocks.iter().map(|block| block.id.as_str()).collect()
    }

    #[test]
    fn a_narrower_rule_inherits_the_wider_rule_without_its_own_fields() {
        let mut rules = ModelRules::default();
        rules.all.codemode = Some(Codemode::Off);
        rules.providers.insert(
            "openai".into(),
            ModelRule {
                compact_at: Some(60),
                ..ModelRule::default()
            },
        );
        rules.models.insert(
            "gpt".into(),
            ModelRule {
                compact_at: Some(30),
                codemode: Some(Codemode::On),
                ..ModelRule::default()
            },
        );
        let model = RuleKey::Model {
            id: "gpt".into(),
            provider: "openai".into(),
        };
        let inherited = model.inherited(&rules);
        assert_eq!(inherited.compact_at(), 60);
        assert_eq!(inherited.codemode(), Codemode::Off);
        let provider = RuleKey::Provider("openai".into()).inherited(&rules);
        assert_eq!(provider.compact_at(), 80);
        assert_eq!(RuleKey::All.inherited(&rules).codemode(), Codemode::Only);
        assert_eq!(model.wider(), "All OpenAI models");
        assert_eq!(
            follow_label(&model.wider()),
            "Use All OpenAI models' setting"
        );
        assert_eq!(follow_label("Every model"), "Use Every model's setting");
    }

    #[test]
    fn a_rule_that_sets_nothing_is_not_kept() {
        let mut rules = ModelRules::default();
        let key = RuleKey::Provider("openai".into());
        key.put(
            &mut rules,
            ModelRule {
                codemode: Some(Codemode::On),
                ..ModelRule::default()
            },
        );
        assert!(rules.providers.contains_key("openai"));
        key.put(&mut rules, ModelRule::default());
        assert!(rules.providers.is_empty());
    }

    #[test]
    fn limits_match_the_mock_problems() {
        assert_eq!(parse_limit("", 0, true), Ok(None));
        assert_eq!(parse_limit(" 8192 ", 0, true), Ok(Some(8192)));
        assert_eq!(
            parse_limit("1.5", 0, true),
            Err("Context limit must be a whole number of tokens.".into())
        );
        assert_eq!(
            parse_limit("1000", 0, true),
            Err("Context limit must be at least 1,024 tokens.".into())
        );
        assert_eq!(
            parse_limit("300000", 200_000, true),
            Err("Up to 200,000 for this model.".into())
        );
        assert_eq!(
            parse_limit("1048577", 1_048_576, false),
            Err("Up to 1,048,576 for these models.".into())
        );
        assert_eq!(parse_compact_at("10"), Ok(Some(10)));
        assert_eq!(parse_compact_at("100"), Ok(Some(100)));
        for bad in ["9", "101", "x"] {
            assert_eq!(
                parse_compact_at(bad),
                Err("Compact at must be a whole number from 10 to 100%.".into())
            );
        }
    }

    #[test]
    fn the_stack_always_shows_both_agent_parts_and_keeps_them_in_their_part() {
        let stack = model_stack(&[prompt("a", PromptPart::System)]);
        assert_eq!(ids(&stack), ["a", "agent-system", "agent-reminder"]);
        let stack = model_stack(&[]);
        assert_eq!(ids(&stack), ["agent-system", "agent-reminder"]);
        let held = moved(&stack, "agent-system", PromptPart::Reminder, 0);
        assert_eq!(held, stack);
        let stack = [stack.clone(), vec![prompt("b", PromptPart::Reminder)]].concat();
        let up = send_as(&stack, "b", PromptPart::System);
        assert_eq!(ids(&up), ["agent-system", "b", "agent-reminder"]);
        assert_eq!(up[1].part, PromptPart::System);
        let first = moved(&up, "b", PromptPart::System, 0);
        assert_eq!(ids(&first), ["b", "agent-system", "agent-reminder"]);
    }

    #[test]
    fn rows_say_what_a_rule_sets() {
        let name = |_: &str, id: &str| format!("{id} model");
        assert!(rule_notes(&ModelRule::default(), name).is_empty());
        let rule = ModelRule {
            codemode: Some(Codemode::Off),
            prompts: Some(vec![ModelPromptBlock {
                on: false,
                ..agent_block(PromptPart::Reminder)
            }]),
            compact_at: Some(50),
            compaction: Some(CompactionMode::Provider),
            summary_model: Some(SummaryModel::Model {
                provider_id: "openai".into(),
                model_id: "mini".into(),
            }),
            summary_prompt: Some("short".into()),
            ..ModelRule::default()
        };
        assert_eq!(
            rule_notes(&rule, name).join(" · "),
            "Codemode Off · No model prompts · No reminders · Limits · Provider compacts · \
             Summary by mini model · Own summary prompt"
        );
        let line = model_line(&ListedModel {
            id: "m".into(),
            label: "M".into(),
            window: 200_000,
            efforts: 3,
        });
        assert_eq!(line, "195K context · 3 efforts");
    }
}
