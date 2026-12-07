//! The Models page's calls: the rules for every model, each provider and each model, read with
//! the models the machine's ready accounts offer and the prompt library, and one rule saved at a
//! time.

use crate::api::{
    LibraryPromptRow, ModelPromptRow, ModelRuleModel, ModelRuleProvider, ModelRuleScope,
    ModelRulesPage, PhoneCodemode, PhoneCompaction, PhoneModelRule, PhoneModelRuleSave,
    PhonePromptPart, PhoneSummaryModel, ProviderModels,
};
use crate::machines::{self, describe};
use futures_util::future::join3;
use kanto_client::{
    configuration::ModelRulesConnection, connection::ClientError, prompts::PromptConnection,
};
use kanto_contracts::{
    configuration::{Codemode, CompactionMode},
    prompts::{LibraryPrompt, PromptKind},
    providers::{
        inventory::find_provider,
        model_rules::{
            ModelPromptBlock, ModelPromptSource, ModelRule, ModelRulesSnapshot, PromptPart,
            SummaryModel,
        },
    },
};

/// The providers whose runtime adapters compact a chat on the provider's server.
const SERVER_COMPACTION: [&str; 1] = ["openai"];

pub(crate) async fn page(machine_id: String) -> Result<ModelRulesPage, String> {
    let connection = machines::connection(&machine_id)?;
    let (menu, snapshot, library) = join3(
        crate::composer::model_menu(machine_id),
        connection.load_model_rules(),
        connection.list_prompts(),
    )
    .await;
    let snapshot = snapshot.map_err(describe)?;
    let library = library.map_err(describe)?;
    Ok(build(snapshot, menu?.accounts, library.prompts))
}

/// Groups the ready accounts' models by provider. A model offered by more than one account of a
/// provider shows once, with every account and the biggest context window.
fn build(
    snapshot: ModelRulesSnapshot,
    accounts: Vec<ProviderModels>,
    prompts: Vec<LibraryPrompt>,
) -> ModelRulesPage {
    let rules = snapshot.rules;
    let rule = |rule: Option<&ModelRule>| rule.map(PhoneModelRule::from).unwrap_or_default();
    let mut providers: Vec<ModelRuleProvider> = Vec::new();
    for account in accounts.into_iter().filter(|account| account.ready) {
        let at = match providers
            .iter()
            .position(|known| known.id == account.provider_id)
        {
            Some(at) => at,
            None => {
                let id = account.provider_id.clone();
                providers.push(ModelRuleProvider {
                    label: find_provider(&id)
                        .map_or_else(|| id.clone(), |provider| provider.label.to_owned()),
                    logo_svg: account.logo_svg.clone(),
                    compacts_on_server: SERVER_COMPACTION.contains(&id.as_str()),
                    rule: rule(rules.providers.get(&id)),
                    models: Vec::new(),
                    id,
                });
                providers.len() - 1
            }
        };
        let models = &mut providers[at].models;
        for model in account.models {
            if let Some(known) = models.iter_mut().find(|known| known.id == model.id) {
                known.context_window = known.context_window.max(model.context_window);
                known.accounts.push(account.account_label.clone());
                continue;
            }
            models.push(ModelRuleModel {
                rule: rule(rules.models.get(&model.id)),
                efforts: model.efforts.len().saturating_sub(1) as u32,
                context_window: model.context_window,
                accounts: vec![account.account_label.clone()],
                id: model.id,
                label: model.label,
            });
        }
    }
    providers.retain(|provider| !provider.models.is_empty());
    ModelRulesPage {
        revision: snapshot.revision,
        all: PhoneModelRule::from(&rules.all),
        providers,
        prompts: prompts.into_iter().map(LibraryPromptRow::from).collect(),
    }
}

/// Replaces one scope's rule. Nothing is saved if the rules changed since `revision`.
pub(crate) async fn save(
    machine_id: String,
    revision: i64,
    scope: ModelRuleScope,
    rule: PhoneModelRule,
) -> Result<PhoneModelRuleSave, String> {
    let rule = ModelRule::from(rule);
    if !rule.valid() {
        return Err("The rule is out of bounds.".into());
    }
    let connection = machines::connection(&machine_id)?;
    let mut snapshot = connection.load_model_rules().await.map_err(describe)?;
    if snapshot.revision != revision {
        return Ok(PhoneModelRuleSave::Changed);
    }
    match scope {
        ModelRuleScope::All => snapshot.rules.all = rule,
        ModelRuleScope::Provider { id } => {
            snapshot.rules.providers.insert(id, rule);
        }
        ModelRuleScope::Model { id } => {
            snapshot.rules.models.insert(id, rule);
        }
    }
    match connection.save_model_rules(snapshot).await {
        Ok(saved) => Ok(PhoneModelRuleSave::Saved {
            revision: saved.revision,
        }),
        Err(ClientError::Conflict) => Ok(PhoneModelRuleSave::Changed),
        Err(error) => Err(describe(error)),
    }
}

impl From<&ModelRule> for PhoneModelRule {
    fn from(rule: &ModelRule) -> Self {
        Self {
            codemode: rule.codemode.map(Into::into),
            prompts: rule
                .prompts
                .as_ref()
                .map(|blocks| blocks.iter().map(ModelPromptRow::from).collect()),
            context_limit: rule.context_limit,
            compact_at: rule.compact_at,
            compaction: rule.compaction.map(Into::into),
            summary_model: rule.summary_model.clone().map(Into::into),
            summary_prompt: rule.summary_prompt.clone(),
        }
    }
}

impl From<PhoneModelRule> for ModelRule {
    fn from(rule: PhoneModelRule) -> Self {
        Self {
            codemode: rule.codemode.map(Into::into),
            prompts: rule
                .prompts
                .map(|blocks| blocks.into_iter().map(ModelPromptBlock::from).collect()),
            context_limit: rule.context_limit,
            compact_at: rule.compact_at,
            compaction: rule.compaction.map(Into::into),
            summary_model: rule.summary_model.map(Into::into),
            summary_prompt: rule.summary_prompt,
        }
    }
}

impl From<&ModelPromptBlock> for ModelPromptRow {
    fn from(block: &ModelPromptBlock) -> Self {
        Self {
            id: block.id.clone(),
            part: block.part.into(),
            on: block.on,
            prompt_id: match &block.source {
                ModelPromptSource::Agent => None,
                ModelPromptSource::Prompt { prompt_id } => Some(prompt_id.clone()),
            },
        }
    }
}

impl From<ModelPromptRow> for ModelPromptBlock {
    fn from(row: ModelPromptRow) -> Self {
        Self {
            id: row.id,
            part: row.part.into(),
            on: row.on,
            source: match row.prompt_id {
                None => ModelPromptSource::Agent,
                Some(prompt_id) => ModelPromptSource::Prompt { prompt_id },
            },
        }
    }
}

impl From<LibraryPrompt> for LibraryPromptRow {
    fn from(prompt: LibraryPrompt) -> Self {
        Self {
            id: prompt.id,
            name: prompt.name,
            part: prompt.kind.into(),
            body: prompt.body,
            everyone: prompt.everyone.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<PromptKind> for PhonePromptPart {
    fn from(kind: PromptKind) -> Self {
        match kind {
            PromptKind::System => Self::System,
            PromptKind::Reminder => Self::Reminder,
        }
    }
}

impl From<PromptPart> for PhonePromptPart {
    fn from(part: PromptPart) -> Self {
        match part {
            PromptPart::System => Self::System,
            PromptPart::Reminder => Self::Reminder,
        }
    }
}

impl From<PhonePromptPart> for PromptPart {
    fn from(part: PhonePromptPart) -> Self {
        match part {
            PhonePromptPart::System => Self::System,
            PhonePromptPart::Reminder => Self::Reminder,
        }
    }
}

impl From<Codemode> for PhoneCodemode {
    fn from(mode: Codemode) -> Self {
        match mode {
            Codemode::Off => Self::Off,
            Codemode::On => Self::On,
            Codemode::Only => Self::Only,
        }
    }
}

impl From<PhoneCodemode> for Codemode {
    fn from(mode: PhoneCodemode) -> Self {
        match mode {
            PhoneCodemode::Off => Self::Off,
            PhoneCodemode::On => Self::On,
            PhoneCodemode::Only => Self::Only,
        }
    }
}

impl From<CompactionMode> for PhoneCompaction {
    fn from(mode: CompactionMode) -> Self {
        match mode {
            CompactionMode::Kanto => Self::Kanto,
            CompactionMode::Provider => Self::Provider,
        }
    }
}

impl From<PhoneCompaction> for CompactionMode {
    fn from(mode: PhoneCompaction) -> Self {
        match mode {
            PhoneCompaction::Kanto => Self::Kanto,
            PhoneCompaction::Provider => Self::Provider,
        }
    }
}

impl From<SummaryModel> for PhoneSummaryModel {
    fn from(model: SummaryModel) -> Self {
        match model {
            SummaryModel::ThisModel => Self::ThisModel,
            SummaryModel::Model {
                provider_id,
                model_id,
            } => Self::Model {
                provider_id,
                model_id,
            },
        }
    }
}

impl From<PhoneSummaryModel> for SummaryModel {
    fn from(model: PhoneSummaryModel) -> Self {
        match model {
            PhoneSummaryModel::ThisModel => Self::ThisModel,
            PhoneSummaryModel::Model {
                provider_id,
                model_id,
            } => Self::Model {
                provider_id,
                model_id,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{EffortOption, ModelChoice, PhoneModelProtocol};
    use kanto_contracts::providers::model_rules::ModelRules;

    fn model(id: &str, window: Option<u64>, efforts: usize) -> ModelChoice {
        ModelChoice {
            id: id.into(),
            label: id.into(),
            protocol: PhoneModelProtocol::OpenAiResponses,
            input_modalities: None,
            output_modalities: None,
            context_window: window,
            max_input_tokens: None,
            max_output_tokens: None,
            supports_forced_tool_choice: false,
            efforts: (0..efforts)
                .map(|at| EffortOption {
                    key: at.to_string(),
                    label: at.to_string(),
                })
                .collect(),
            notice: None,
            speed_variants: Vec::new(),
        }
    }

    fn account(
        provider: &str,
        label: &str,
        ready: bool,
        models: Vec<ModelChoice>,
    ) -> ProviderModels {
        ProviderModels {
            provider_id: provider.into(),
            logo_svg: None,
            account_id: label.into(),
            account_label: label.into(),
            ready,
            catalog_revision: Some(1),
            models,
        }
    }

    #[test]
    fn models_group_by_provider_once_with_every_account_and_their_rules() {
        let mut rules = ModelRules::default();
        rules.all.codemode = Some(Codemode::On);
        rules.providers.insert(
            "openai".into(),
            ModelRule {
                compact_at: Some(70),
                ..ModelRule::default()
            },
        );
        rules.models.insert(
            "gpt".into(),
            ModelRule {
                context_limit: Some(4096),
                ..ModelRule::default()
            },
        );
        let page = build(
            ModelRulesSnapshot {
                revision: 12,
                rules,
            },
            vec![
                account("openai", "Work", true, vec![model("gpt", Some(8192), 3)]),
                account("openai", "Home", true, vec![model("gpt", Some(16384), 3)]),
                account("openai", "Old", false, vec![model("old", None, 0)]),
                account("custom", "Empty", true, Vec::new()),
            ],
            Vec::new(),
        );
        assert_eq!(page.revision, 12);
        assert_eq!(page.all.codemode, Some(PhoneCodemode::On));
        let [provider] = page.providers.as_slice() else {
            panic!("one provider with models: {:?}", page.providers);
        };
        assert!(provider.compacts_on_server);
        assert_eq!(provider.rule.compact_at, Some(70));
        let [gpt] = provider.models.as_slice() else {
            panic!("one model: {:?}", provider.models);
        };
        assert_eq!(gpt.accounts, ["Work", "Home"]);
        assert_eq!(gpt.context_window, Some(16384));
        assert_eq!(gpt.efforts, 2);
        assert_eq!(gpt.rule.context_limit, Some(4096));
    }

    #[test]
    fn a_rule_keeps_every_field_and_its_stack_through_the_phone() {
        let rule = ModelRule {
            codemode: Some(Codemode::Off),
            prompts: Some(vec![
                ModelPromptBlock {
                    id: "agent-system".into(),
                    part: PromptPart::System,
                    on: false,
                    source: ModelPromptSource::Agent,
                },
                ModelPromptBlock {
                    id: "b1".into(),
                    part: PromptPart::Reminder,
                    on: true,
                    source: ModelPromptSource::Prompt {
                        prompt_id: "terse".into(),
                    },
                },
            ]),
            context_limit: Some(2048),
            compact_at: Some(90),
            compaction: Some(CompactionMode::Provider),
            summary_model: Some(SummaryModel::Model {
                provider_id: "openai".into(),
                model_id: "mini".into(),
            }),
            summary_prompt: Some("kanto-compaction".into()),
        };
        let phone = PhoneModelRule::from(&rule);
        assert_eq!(phone.prompts.as_ref().unwrap()[0].prompt_id, None);
        assert_eq!(
            phone.prompts.as_ref().unwrap()[1].prompt_id.as_deref(),
            Some("terse")
        );
        assert_eq!(ModelRule::from(phone), rule);
        let empty = PhoneModelRule {
            prompts: Some(Vec::new()),
            ..PhoneModelRule::default()
        };
        assert_eq!(ModelRule::from(empty).prompts, Some(Vec::new()));
    }
}
