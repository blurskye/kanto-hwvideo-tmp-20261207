//! Per-model harness settings, chosen from kanto-labs runs. A model that is
//! not listed gets the plain defaults.

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Tuning {
    /// Worked examples in the `exec` description. They helped
    /// DeepSeek and Muse by 10-15 points and did nothing for GPT or Haiku.
    pub script_examples: bool,
}

/// Model id fragments, matched case-insensitively, first match wins.
const TABLE: &[(&str, Tuning)] = &[
    (
        "deepseek",
        Tuning {
            script_examples: true,
        },
    ),
    (
        "muse",
        Tuning {
            script_examples: true,
        },
    ),
];

pub fn tuning(model: Option<&str>) -> Tuning {
    let Some(model) = model.map(str::to_ascii_lowercase) else {
        return Tuning::default();
    };
    TABLE
        .iter()
        .find(|(fragment, _)| model.contains(fragment))
        .map_or_else(Tuning::default, |(_, tuning)| *tuning)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_model_families_and_defaults_the_rest() {
        assert!(tuning(Some("deepseek-v4-pro")).script_examples);
        assert!(tuning(Some("opencode/Muse-2")).script_examples);
        assert_eq!(tuning(Some("gpt-6.1-sol")), Tuning::default());
        assert_eq!(tuning(None), Tuning::default());
    }
}
