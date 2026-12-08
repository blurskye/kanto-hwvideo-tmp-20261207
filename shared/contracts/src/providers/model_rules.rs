//! Sparse machine model rules. The same exact model ID shares its model rule
//! across providers; a provider rule supplies the defaults for that provider.
use crate::configuration::{Codemode, CompactionMode, SearchSettings};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const DEFAULT_COMPACT_AT: u8 = 80;
pub const DEFAULT_COMPACTION_PROMPT: &str = "kanto-compaction";
pub const MIN_CONTEXT_LIMIT: u64 = 1024;

/// A summary override is atomic: the model and its provider inherit together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SummaryModel {
    ThisModel,
    Model {
        provider_id: String,
        model_id: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptPart {
    System,
    Reminder,
}

/// One ordered row around the agent's system or reminder part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelPromptBlock {
    pub id: String,
    pub part: PromptPart,
    pub on: bool,
    pub source: ModelPromptSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ModelPromptSource {
    Agent,
    Prompt { prompt_id: String },
}

/// Missing fields inherit. An empty prompt stack explicitly replaces the wider
/// stack with just the default agent parts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModelRule {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codemode: Option<Codemode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompts: Option<Vec<ModelPromptBlock>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_limit: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compact_at: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compaction: Option<CompactionMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary_model: Option<SummaryModel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary_prompt: Option<String>,
}

pub fn valid_compact_at(percent: u8) -> bool {
    (10..=100).contains(&percent)
}

impl ModelRule {
    /// Bounds independent of provider catalog and library availability.
    pub fn valid(&self) -> bool {
        let valid_id = |id: &str| SearchSettings::valid_id(id);
        self.context_limit
            .is_none_or(|limit| limit >= MIN_CONTEXT_LIMIT)
            && self.compact_at.is_none_or(valid_compact_at)
            && self.summary_prompt.as_deref().is_none_or(valid_id)
            && match &self.summary_model {
                Some(SummaryModel::Model {
                    provider_id,
                    model_id,
                }) => valid_id(provider_id) && valid_id(model_id),
                _ => true,
            }
            && self.prompts.as_ref().is_none_or(|blocks| {
                let mut ids = BTreeSet::new();
                let mut parts = BTreeSet::new();
                blocks.len() <= 128
                    && blocks.iter().all(|block| {
                        valid_id(&block.id)
                            && ids.insert(&block.id)
                            && match &block.source {
                                ModelPromptSource::Agent => parts.insert(block.part),
                                ModelPromptSource::Prompt { prompt_id } => valid_id(prompt_id),
                            }
                    })
            })
    }

    pub fn codemode(&self) -> Codemode {
        self.codemode.unwrap_or_default()
    }

    pub fn compact_at(&self) -> u8 {
        self.compact_at.unwrap_or(DEFAULT_COMPACT_AT)
    }

    pub fn compaction(&self) -> CompactionMode {
        self.compaction.unwrap_or_default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModelRules {
    #[serde(rename = "*", skip_serializing_if = "is_empty")]
    pub all: ModelRule,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub providers: BTreeMap<String, ModelRule>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub models: BTreeMap<String, ModelRule>,
}

fn is_empty(rule: &ModelRule) -> bool {
    *rule == ModelRule::default()
}

impl ModelRules {
    pub fn valid(&self) -> bool {
        self.all.valid()
            && self
                .providers
                .iter()
                .chain(&self.models)
                .all(|(id, rule)| SearchSettings::valid_id(id) && rule.valid())
    }

    /// Discard empty scopes; an explicit empty prompt stack is not an empty rule.
    pub fn remove_empty_scopes(&mut self) {
        self.providers.retain(|_, rule| !is_empty(rule));
        self.models.retain(|_, rule| !is_empty(rule));
    }

    /// Resolve a model's saved intent, not the adapter's execution capabilities.
    pub fn resolve(&self, provider_id: &str, model_id: &str) -> ModelRule {
        let model = self.models.get(model_id);
        let provider = self.providers.get(provider_id);
        macro_rules! field {
            ($name:ident) => {
                model
                    .and_then(|rule| rule.$name.clone())
                    .or_else(|| provider.and_then(|rule| rule.$name.clone()))
                    .or_else(|| self.all.$name.clone())
            };
        }
        ModelRule {
            codemode: field!(codemode).or(Some(Codemode::default())),
            prompts: field!(prompts).or_else(|| Some(Vec::new())),
            context_limit: field!(context_limit),
            compact_at: field!(compact_at).or(Some(DEFAULT_COMPACT_AT)),
            compaction: field!(compaction).or(Some(CompactionMode::default())),
            summary_model: field!(summary_model).or(Some(SummaryModel::ThisModel)),
            summary_prompt: field!(summary_prompt)
                .or_else(|| Some(DEFAULT_COMPACTION_PROMPT.into())),
        }
    }
}

/// Model rules and the machine configuration revision that guards edits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelRulesSnapshot {
    pub revision: i64,
    pub rules: ModelRules,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrower_fields_win_and_can_follow_again_independently() {
        let mut rules = ModelRules::default();
        rules.all = ModelRule {
            codemode: Some(Codemode::Off),
            compact_at: Some(92),
            summary_model: Some(SummaryModel::Model {
                provider_id: "other".into(),
                model_id: "summary".into(),
            }),
            ..ModelRule::default()
        };
        rules.providers.insert(
            "provider".into(),
            ModelRule {
                codemode: Some(Codemode::On),
                context_limit: Some(8192),
                ..ModelRule::default()
            },
        );
        let mut rule = ModelRule {
            compact_at: Some(30),
            summary_model: Some(SummaryModel::ThisModel),
            ..ModelRule::default()
        };
        rules.models.insert("model".into(), rule.clone());
        let effective = rules.resolve("provider", "model");
        assert_eq!(effective.codemode(), Codemode::On);
        assert_eq!(effective.context_limit, Some(8192));
        assert_eq!(effective.compact_at(), 30);
        assert_eq!(effective.summary_model, Some(SummaryModel::ThisModel));

        rule.summary_model = None;
        rules.models.insert("model".into(), rule);
        let effective = rules.resolve("different", "model");
        assert_eq!(effective.codemode(), Codemode::Off);
        assert_eq!(effective.context_limit, None);
        assert_eq!(effective.compact_at(), 30);
        assert_eq!(effective.summary_model, rules.all.summary_model);
    }

    #[test]
    fn empty_stack_replaces_wider_stack_and_survives_wire_roundtrip() {
        let mut rules = ModelRules::default();
        rules.all.prompts = Some(vec![ModelPromptBlock {
            id: "agent-system".into(),
            part: PromptPart::System,
            on: false,
            source: ModelPromptSource::Agent,
        }]);
        rules.models.insert(
            "model".into(),
            ModelRule {
                prompts: Some(vec![]),
                ..Default::default()
            },
        );
        rules.models.insert("empty".into(), ModelRule::default());
        rules.remove_empty_scopes();
        let restored: ModelRules =
            serde_json::from_value(serde_json::to_value(&rules).unwrap()).unwrap();
        assert!(restored.valid());
        assert!(!restored.models.contains_key("empty"));
        assert_eq!(restored.resolve("p", "model").prompts, Some(vec![]));
        assert_eq!(restored.resolve("p", "other").prompts, rules.all.prompts);
    }

    #[test]
    fn model_rule_bounds_match_the_controls() {
        let mut rule = ModelRule {
            compact_at: Some(10),
            context_limit: Some(1024),
            ..Default::default()
        };
        assert!(rule.valid());
        rule.compact_at = Some(100);
        assert!(rule.valid());
        for invalid in [9, 101] {
            rule.compact_at = Some(invalid);
            assert!(!rule.valid());
        }
        rule.compact_at = None;
        rule.context_limit = Some(1023);
        assert!(!rule.valid());
    }
}
