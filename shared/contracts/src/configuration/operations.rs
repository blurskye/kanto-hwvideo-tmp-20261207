//! One original configuration intent. References describe identity, never grants.
use super::{context_editor::application_language, Configuration};
use serde::{Deserialize, Serialize};

pub const SUBMIT: &str = "/api/app/configuration/operations/submit";
pub const STATUS: &str = "/api/app/configuration/operations/status";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigurationOperationReference {
    pub runtime_id: String,
    pub nonce: String,
    pub fingerprint: String,
}
impl ConfigurationOperationReference {
    pub fn valid(&self) -> bool {
        crate::identity::valid_runtime_id(&self.runtime_id)
            && hex(&self.nonce, 64)
            && hex(&self.fingerprint, 64)
    }
}
fn hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

// No Debug: original text belongs in its explicit editor/review, not diagnostics.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubmitConfigurationOperation {
    pub reference: ConfigurationOperationReference,
    pub configuration: Configuration,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigurationOperationReceipt {
    pub reference: ConfigurationOperationReference,
    pub expected_revision: i64,
    pub configuration: Configuration,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigurationOperationRejection {
    Conflict,
    Invalid,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
// One short-lived value per settings save; boxing would change every constructor and pattern
// across the crates that share this wire type for a few hundred bytes on the stack.
#[allow(clippy::large_enum_variant)]
pub enum ConfigurationOperationStatus {
    /// Absence is not proof that a lost submit was refused, nor replay permission.
    NotObserved {
        reference: ConfigurationOperationReference,
    },
    Accepted(ConfigurationOperationReceipt),
    Rejected {
        reference: ConfigurationOperationReference,
        expected_revision: i64,
        reason: ConfigurationOperationRejection,
    },
}
impl ConfigurationOperationStatus {
    pub fn reference(&self) -> &ConfigurationOperationReference {
        match self {
            Self::NotObserved { reference } | Self::Rejected { reference, .. } => reference,
            Self::Accepted(receipt) => &receipt.reference,
        }
    }
    /// Receipt publication checks the retained original intent, not today's draft.
    pub fn matches(&self, submitted: &SubmitConfigurationOperation) -> bool {
        if !self.valid_for(&submitted.reference) {
            return false;
        }
        match self {
            Self::Accepted(receipt) => {
                if receipt.expected_revision != submitted.configuration.revision {
                    return false;
                }
                let mut expected = submitted.configuration.clone();
                expected.revision = receipt.configuration.revision;
                for (choice, saved) in expected
                    .preferences
                    .editor
                    .language_servers
                    .iter_mut()
                    .zip(&receipt.configuration.preferences.editor.language_servers)
                {
                    if application_language(&choice.language)
                        == application_language(&saved.language)
                    {
                        choice.language.clone_from(&saved.language);
                    }
                }
                expected.machine_name = match expected.machine_name {
                    Some(name) => Some(name.trim().to_owned()),
                    // An omitted name preserves the saved name. Only accept the
                    // same bounded metadata the configuration writer accepts.
                    None => receipt
                        .configuration
                        .machine_name
                        .as_ref()
                        .filter(|name| super::valid_machine_name(name))
                        .cloned(),
                };
                for (agent, saved) in expected
                    .agents
                    .iter_mut()
                    .zip(&receipt.configuration.agents)
                {
                    agent.name = agent.name.trim().to_owned();
                    let effort = agent.default_thinking_variant.trim();
                    if (effort.is_empty() || effort.eq_ignore_ascii_case("default"))
                        && crate::providers::ThinkingVariant::from_wire(
                            &saved.default_thinking_variant,
                        )
                        .is_some_and(|variant| variant.label() == saved.default_thinking_variant)
                    {
                        // The runtime chooses this only for unspecified effort;
                        // explicit pins must still match byte-for-byte.
                        agent
                            .default_thinking_variant
                            .clone_from(&saved.default_thinking_variant);
                    }
                }
                expected == receipt.configuration
            }
            Self::Rejected {
                expected_revision, ..
            } => *expected_revision == submitted.configuration.revision,
            Self::NotObserved { .. } => true,
        }
    }
    pub fn valid_for(&self, reference: &ConfigurationOperationReference) -> bool {
        if !reference.valid() || self.reference() != reference {
            return false;
        }
        match self {
            Self::Accepted(receipt) => {
                receipt.expected_revision > 0
                    && receipt.expected_revision.checked_add(1)
                        == Some(receipt.configuration.revision)
            }
            // Invalid revisions may themselves be the original recorded refusal.
            Self::Rejected { .. } | Self::NotObserved { .. } => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::StoredAgent;

    #[test]
    fn receipt_accepts_save_normalization_but_not_edits_to_explicit_pins() {
        let reference = ConfigurationOperationReference {
            runtime_id: "a".repeat(32),
            nonce: "b".repeat(64),
            fingerprint: "c".repeat(64),
        };
        let mut submitted = SubmitConfigurationOperation {
            reference: reference.clone(),
            configuration: Configuration {
                revision: 1,
                agents: vec![StoredAgent {
                    id: "reviewer".into(),
                    name: " Reviewer ".into(),
                    is_main_agent: false,
                    is_subagent: true,
                    description: "Review for correctness".into(),
                    icon: String::new(),
                    provider: String::new(),
                    model: String::new(),
                    default_thinking_variant: "Default".into(),
                    prompt: String::new(),
                    tools: None,
                    tail: None,
                    model_selection: None,
                }],
                ..Default::default()
            },
        };
        let mut saved = submitted.configuration.clone();
        saved.revision += 1;
        saved.machine_name = Some("Previously saved".into());
        saved.agents[0].name = "Reviewer".into();
        saved.agents[0].default_thinking_variant = "None".into();
        let status = ConfigurationOperationStatus::Accepted(ConfigurationOperationReceipt {
            reference,
            expected_revision: 1,
            configuration: saved,
        });
        assert!(status.matches(&submitted));
        submitted.configuration.agents[0].default_thinking_variant = "High".into();
        assert!(!status.matches(&submitted));
    }

    #[test]
    fn strict_original_reference_and_status_never_accept_grants_or_other_identity() {
        let reference = ConfigurationOperationReference {
            runtime_id: "a".repeat(32),
            nonce: "b".repeat(64),
            fingerprint: "c".repeat(64),
        };
        let status = ConfigurationOperationStatus::NotObserved {
            reference: reference.clone(),
        };
        assert!(status.valid_for(&reference));
        let mut other = reference.clone();
        other.nonce = "d".repeat(64);
        assert!(!status.valid_for(&other));
        let mut wire = serde_json::to_value(&reference).unwrap();
        wire["principal"] = "admin".into();
        assert!(serde_json::from_value::<ConfigurationOperationReference>(wire).is_err());
        let mut wire = serde_json::to_value(status).unwrap();
        wire["NotObserved"]["grant"] = true.into();
        assert!(serde_json::from_value::<ConfigurationOperationStatus>(wire).is_err());
    }
}
