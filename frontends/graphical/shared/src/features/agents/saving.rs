//! Agents publish only their slice of the existing revisioned configuration.
use super::state::{agent_from_store, AgentConfig};
use crate::{
    features::{draft::Activity, run_view},
    models::AppState,
};
use dioxus::prelude::*;
use kanto_client::configuration::ConfigurationConnection;
use kanto_contracts::configuration::{Configuration, StoredAgent};

pub(crate) fn projection(agents: &[AgentConfig]) -> Vec<StoredAgent> {
    agents.iter().map(StoredAgent::from).collect()
}
pub(super) fn dirty(state: &AppState) -> bool {
    state
        .configuration
        .as_ref()
        .is_some_and(|saved| projection(&state.agents.items) != saved.agents)
}

/// Three-way per-profile merge; overlapping changes require explicit review,
/// not whole-text last-writer-wins. Deletion/addition are subject to the same rule.
pub(super) fn merge(
    base: &[StoredAgent],
    draft: &[StoredAgent],
    latest: &[StoredAgent],
) -> Result<Vec<StoredAgent>, Vec<String>> {
    let mut merged = latest.to_vec();
    let mut conflicts = Vec::new();
    let mut ids = std::collections::BTreeSet::new();
    ids.extend(base.iter().map(|a| a.id.clone()));
    ids.extend(draft.iter().map(|a| a.id.clone()));
    for id in ids {
        let old = base.iter().find(|a| a.id == id);
        let edited = draft.iter().find(|a| a.id == id);
        let current = latest.iter().find(|a| a.id == id);
        if edited == old {
            continue;
        }
        if current != old && current != edited {
            conflicts.push(id);
            continue;
        }
        match (merged.iter().position(|a| a.id == id), edited) {
            (Some(index), Some(agent)) => merged[index] = agent.clone(),
            (Some(index), None) => {
                merged.remove(index);
            }
            (None, Some(agent)) => merged.push(agent.clone()),
            (None, None) => {}
        }
    }
    if conflicts.is_empty() {
        Ok(merged)
    } else {
        Err(conflicts)
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct SavedConflict {
    base: Vec<StoredAgent>,
    latest: Option<Configuration>,
}

impl SavedConflict {
    pub(crate) fn new(base: Vec<StoredAgent>) -> Self {
        Self { base, latest: None }
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Conflict {
    pub base: Vec<StoredAgent>,
    pub latest: Configuration,
}

pub(super) fn comparison(state: &AppState) -> Option<Conflict> {
    let conflict = state.agents.save_conflict.as_ref()?;
    let latest = conflict.latest.as_ref()?;
    if state
        .configuration
        .as_ref()
        .is_some_and(|known| known.revision > latest.revision)
    {
        return None;
    }
    Some(Conflict {
        base: conflict.base.clone(),
        latest: latest.clone(),
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum InvalidField {
    Name,
    Description,
    Instructions,
}

impl InvalidField {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Name => "Check the name",
            Self::Description => "Shorten the description",
            Self::Instructions => "Shorten the instructions",
        }
    }

    pub(super) fn tab(self) -> usize {
        match self {
            Self::Name | Self::Description => 0,
            Self::Instructions => 2,
        }
    }
}

pub(super) fn invalid_field(agent: &AgentConfig) -> Option<InvalidField> {
    if agent.name.trim().is_empty()
        || agent.name.len() > kanto_contracts::configuration::MAX_AGENT_NAME_BYTES
    {
        Some(InvalidField::Name)
    } else if agent.description.len() > 8192 {
        Some(InvalidField::Description)
    } else if agent.prompt.len() > 256 * 1024 {
        Some(InvalidField::Instructions)
    } else {
        None
    }
}

pub(super) fn save_error(state: &AppState) -> bool {
    !state.configuration_status.is_empty()
        && state.settings.error.as_deref() == Some(state.configuration_status.as_str())
}

pub(super) fn save(mut app: Signal<AppState>) {
    let invalid = {
        let state = app.peek();
        if state.configuration_pending || !dirty(&state) {
            return;
        }
        state.agents.items.iter().find_map(invalid_field)
    };
    if let Some(field) = invalid {
        app.with_mut(|state| {
            state.configuration_status = field.label().into();
            state.settings.error = Some(field.label().into());
        });
    } else {
        // The configuration owner starts and retains the write before returning.
        drop(super::super::configuration::save_agents(app));
    }
}

pub(super) fn read_saved(mut app: Signal<AppState>) {
    if app.peek().configuration_pending
        || app.peek().configuration_edit.composing
        || app.peek().agents.save_conflict.is_none()
    {
        return;
    }
    let source = run_view::capture(app);
    app.write().configuration_pending = true;
    source.clone().spawn(async move {
        let result = match source.owner_endpoint() {
            Ok(endpoint) => endpoint.load_configuration().await,
            Err(error) => Err(error),
        };
        if !source.authority_current() {
            return;
        }
        let root_current = source.root_current();
        app.with_mut(|state| {
            state.configuration_pending = false;
            if !root_current {
                return;
            }
            let Some(conflict) = &mut state.agents.save_conflict else {
                return;
            };
            match result {
                Ok(latest)
                    if state
                        .configuration
                        .as_ref()
                        .is_none_or(|known| known.revision <= latest.revision) =>
                {
                    conflict.latest = Some(latest);
                    state.configuration_status = "Compare the saved profiles.".into();
                }
                _ => {
                    state.configuration_status = "Couldn't read saved profiles.".into();
                }
            }
        });
    });
}
pub(super) fn discard(mut app: Signal<AppState>) {
    if app.peek().configuration_pending
        || app.peek().configuration_edit.composing
        || app.peek().agents.save_conflict.is_some()
    {
        return;
    }
    let saved = app.peek().configuration.clone();
    if let Some(saved) = saved {
        app.with_mut(|s| {
            s.agents.items = saved.agents.into_iter().map(agent_from_store).collect();
            s.configuration_edit = Activity::default();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(id: &str) -> StoredAgent {
        StoredAgent {
            tools: None,
            id: id.into(),
            name: id.into(),
            is_main_agent: false,
            is_subagent: false,
            description: String::new(),
            icon: "agent".into(),
            provider: "unavailable".into(),
            model: "exact/pin".into(),
            model_selection: None,
            default_thinking_variant: "future-effort".into(),
            prompt: "原\r\n\n👩‍💻".into(),
            tail: None,
        }
    }
    #[test]
    fn projection_preserves_unknown_effort_disabled_roles_and_exact_prompt() {
        let old = profile("a");
        let mut draft = agent_from_store(old.clone());
        draft.name = "New".into();
        let projected = projection(&[draft]);
        assert_eq!(projected[0].prompt, old.prompt);
        assert_eq!(projected[0].default_thinking_variant, "future-effort");
        assert_eq!(projected[0].model, "exact/pin");
        assert!(!projected[0].is_main_agent && !projected[0].is_subagent);
    }
    #[test]
    fn merge_combines_independent_profiles_and_rejects_overlapping_edits_and_deletion() {
        let base = vec![profile("a"), profile("b")];
        let mut draft = base.clone();
        draft[0].name = "Local".into();
        let mut latest = base.clone();
        latest[1].prompt = "Remote\r\n".into();
        let merged = merge(&base, &draft, &latest).unwrap();
        assert_eq!(
            merged.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            vec!["a", "b"]
        );
        assert_eq!(merged.iter().find(|a| a.id == "a").unwrap().name, "Local");
        assert_eq!(
            merged.iter().find(|a| a.id == "b").unwrap().prompt,
            "Remote\r\n"
        );
        latest[0].prompt = "Changed elsewhere".into();
        assert_eq!(merge(&base, &draft, &latest).unwrap_err(), vec!["a"]);
        assert_eq!(merge(&base, &draft[1..], &latest).unwrap_err(), vec!["a"]);
    }
    #[test]
    fn stored_profile_keeps_its_model() {
        let mut stored = profile("claude");
        stored.model = "claude-sonnet-4-5".into();
        let agent = agent_from_store(stored);
        let projected = projection(&[agent]);
        assert_eq!(projected[0].model, "claude-sonnet-4-5");
    }
}
