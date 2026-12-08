//! Bounded cosmetic layout and browser tab ids; never authority or credentials.
use super::{Scope, State, Tool};
use crate::{
    models::AppState,
    platform::preferences::{self, Preference},
};
use dioxus::prelude::*;
use serde::{Deserialize, Serialize};

const VERSION: u8 = 3;
pub(super) const MAX_ENTRIES: usize = 12;
const MAX_BYTES: usize = preferences::MAX_BYTES;
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Layout {
    scope: Scope,
    width: Option<f64>,
    /// Tool tabs in order.
    tabs: Vec<Tool>,
    /// Index of the selected tab in `tabs`.
    active: Option<usize>,
    #[serde(default)]
    browser_tabs: Vec<Option<super::web_tabs::Binding>>,
    /// Whether you last opened or closed this chat's panel yourself.
    #[serde(default)]
    chosen: Option<bool>,
}
impl Layout {
    pub(super) fn capture(entry: &super::state::Entry) -> Self {
        Self {
            scope: entry.scope.clone(),
            width: entry.committed_width.map(|w| w.clamp(360.0, 16384.0)),
            tabs: entry.tabs.iter().map(|tab| tab.tool).collect(),
            active: entry.tabs.iter().position(|tab| tab.id == entry.active),
            browser_tabs: entry
                .tabs
                .iter()
                .map(|tab| tab.browser.binding.clone())
                .collect(),
            chosen: entry.chosen,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    entries: Vec<Layout>,
}
impl Record {
    fn decode(raw: &str) -> Result<Self, String> {
        let invalid = || "Saved layout couldn't be read.".to_owned();
        if raw.len() > MAX_BYTES {
            return Err(invalid());
        }
        let record: Self = serde_json::from_str(raw).map_err(|_| invalid())?;
        if record.version != VERSION || record.entries.len() > MAX_ENTRIES {
            return Err(invalid());
        }
        for (index, layout) in record.entries.iter().enumerate() {
            let scope = &layout.scope;
            let valid_label =
                |s: &str| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control);
            if !valid_label(&scope.runtime_id)
                || !valid_label(&scope.principal_id)
                || scope.chat_id < 0
                || scope
                    .project_directory_id
                    .as_ref()
                    .is_some_and(|p| !valid_label(p))
                || layout
                    .width
                    .is_some_and(|w| !w.is_finite() || !(360.0..=16384.0).contains(&w))
                || (!layout.browser_tabs.is_empty()
                    && layout.browser_tabs.len() != layout.tabs.len())
                || layout
                    .browser_tabs
                    .iter()
                    .enumerate()
                    .any(|(slot, binding)| {
                        binding.as_ref().is_some_and(|binding| {
                            layout.tabs.get(slot) != Some(&Tool::Browser)
                                || binding.tab == 0
                                || !kanto_contracts::browser::valid_profile(&binding.profile)
                                || layout.browser_tabs[..slot].iter().flatten().any(|other| {
                                    other.profile == binding.profile && other.tab == binding.tab
                                })
                        })
                    })
                || layout.active.is_some_and(|i| i >= layout.tabs.len())
                || Tool::ALL.into_iter().chain(Tool::PLACES).any(|tool| {
                    !tool.repeats() && layout.tabs.iter().filter(|t| **t == tool).count() > 1
                })
                || record.entries[..index]
                    .iter()
                    .any(|other| other.scope == *scope)
            {
                return Err(invalid());
            }
        }
        Ok(record)
    }
    fn capture(state: &State) -> Result<String, String> {
        // Unsent numeric owners are session-local. Never restore a retired
        // chat-zero pane as the next fresh draft's tool/model owner.
        let mut entries: Vec<_> = state
            .entries
            .iter()
            .filter(|entry| entry.scope.chat_id > 0)
            .collect();
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.layout_revision));
        let mut record = Self {
            version: VERSION,
            entries: entries
                .into_iter()
                .take(MAX_ENTRIES)
                .map(Layout::capture)
                .collect(),
        };
        loop {
            let raw = serde_json::to_string(&record).map_err(|e| e.to_string())?;
            if raw.len() <= MAX_BYTES {
                Self::decode(&raw)?;
                return Ok(raw);
            }
            // Bound only cosmetic saved layout metadata, never mounted models.
            if record.entries.pop().is_none() {
                return Err("Workspace layout could not be bounded.".into());
            }
        }
    }
    fn restore(self, state: &mut State, before_await: u64) -> bool {
        // Reject stale values per scope, not by dropping every other scope's
        // saved layout when the user edits one pane during the startup read.
        let mut applied = false;
        for layout in self.entries {
            // Persisted labels omit numeric owner identity. They may decorate
            // only untouched layouts, never replace a visited native pane.
            let existing = state
                .entries
                .iter()
                .position(|e| e.scope.labels_match(&layout.scope));
            if existing.is_some_and(|i| {
                state.entries[i].open
                    || !state.entries[i].untouched()
                    || (state.entries[i].scope.owner.is_some()
                        && state.entries[i].layout_revision != 0)
                    || state.entries[i].layout_revision > before_await
            }) {
                continue;
            }
            let entry = if let Some(index) = existing {
                &mut state.entries[index]
            } else {
                state.ensure(layout.scope)
            };
            entry.open = false;
            entry.chosen = layout.chosen;
            entry.width = layout.width;
            entry.committed_width = layout.width;
            entry.tabs.clear();
            let ids: Vec<_> = layout.tabs.iter().map(|tool| entry.push(*tool)).collect();
            for (id, binding) in ids.iter().zip(layout.browser_tabs) {
                if let Some(tab) = entry
                    .tabs
                    .iter_mut()
                    .find(|tab| tab.id == *id && tab.tool == Tool::Browser)
                {
                    tab.browser.binding = binding;
                }
            }
            entry.active = layout
                .active
                .and_then(|i| ids.get(i))
                .or(ids.first())
                .copied()
                .unwrap_or_default();
            applied = true;
        }
        state.trim_cosmetic_layouts();
        applied
    }
}

#[derive(Clone, Copy)]
pub(super) struct Status {
    pub error: Signal<Option<String>>,
}

pub(super) fn provide(app: Signal<AppState>) {
    let mut status = use_context_provider(|| Status {
        error: Signal::new(None),
    });
    // SSR has the same closed/default markup as hydration. No server-side
    // preference IO and no test access to a user's device directory.
    #[cfg(all(not(feature = "server"), not(test)))]
    let _driver = use_future(move || async move {
        let mut app = app;
        let before_await = app.peek().workspace.layout_revision;
        let loaded = preferences::load(Preference::Workspace).await;
        match loaded {
            // The layout is cosmetic: one this build can't read is dropped, and the next
            // layout change replaces it.
            Ok(Some(raw)) => {
                if let Ok(record) = Record::decode(&raw) {
                    app.with_mut(|state| record.restore(&mut state.workspace, before_await));
                }
            }
            Ok(None) => {}
            Err(error) => status.error.set(Some(error)),
        }
        let mut persisted = before_await;
        loop {
            futures_timer::Delay::new(std::time::Duration::from_millis(300)).await;
            let revision = app.peek().workspace.layout_revision;
            if revision == persisted {
                continue;
            }
            // Coalesce keyboard bursts. Pointer motion never advances this
            // revision: only a completed drag, explicit section or admission does.
            futures_timer::Delay::new(std::time::Duration::from_millis(300)).await;
            if app.peek().workspace.layout_revision != revision {
                continue;
            }
            let raw = Record::capture(&app.peek().workspace);
            let result = match raw {
                Ok(raw) => preferences::save(Preference::Workspace, raw).await,
                Err(error) => Err(error),
            };
            // Serialized saves cannot let an older disk write finish after a
            // newer one. Failed writes retain existing bytes and don't busy-retry.
            persisted = revision;
            status.error.set(result.err());
        }
    });
    #[cfg(any(feature = "server", test))]
    let _ = (app, &mut status, preferences::load, Preference::Workspace);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scope(chat_id: i64) -> Scope {
        Scope {
            runtime_id: "a".repeat(32),
            principal_id: "owner".into(),
            chat_id,
            project_directory_id: Some("project".into()),
            owner: None,
        }
    }
    #[test]
    fn reload_keeps_width_and_tabs_but_restores_closed_without_visiting_tools() {
        let scope = scope(7);
        let mut state = State::default();
        state.toggle(scope.clone());
        state.add(&scope, Tool::Terminal);
        state.add(&scope, Tool::Terminal);
        state.add(&scope, Tool::Browser);
        let browser = state.get(&scope).unwrap().tabs[2].id;
        state.select(&scope, browser);
        state.commit_width(&scope, Some(712.0));
        let raw = Record::capture(&state).unwrap();
        assert!(!raw.contains("open"));
        assert!(!raw.contains("session_id"));
        let mut reloaded = State::default();
        assert!(Record::decode(&raw).unwrap().restore(&mut reloaded, 0));
        let entry = reloaded.get(&scope).unwrap();
        assert!(!entry.open);
        assert_eq!(entry.width, Some(712.0));
        let labels: Vec<_> = entry.tabs.iter().map(|tab| tab.label()).collect();
        assert_eq!(labels, ["Terminal", "Terminal 2", "Browser"]);
        assert_eq!(
            entry.chosen,
            Some(true),
            "opening it yourself is remembered"
        );
        assert_eq!(entry.tool(), Some(Tool::Browser));
        assert!(entry.untouched());
    }
    #[test]
    fn reload_restores_browser_bindings_and_drops_pages_missing_from_the_session() {
        let scope = scope(7);
        let mut state = State::default();
        state.toggle(scope.clone());
        for remote in [1, 2] {
            let id = state.add(&scope, Tool::Browser).unwrap();
            state
                .get_mut(&scope)
                .unwrap()
                .tabs
                .iter_mut()
                .find(|tab| tab.id == id)
                .unwrap()
                .browser
                .binding = Some(super::super::web_tabs::Binding {
                profile: "sandbox".into(),
                session: 7,
                tab: remote,
            });
        }
        let raw = Record::capture(&state).unwrap();
        let mut restored = State::default();
        Record::decode(&raw).unwrap().restore(&mut restored, 0);
        let entry = restored.get_mut(&scope).unwrap();
        assert_eq!(
            entry
                .tabs
                .iter()
                .map(|tab| tab.browser.binding.as_ref().unwrap().tab)
                .collect::<Vec<_>>(),
            [1, 2]
        );
        let view = serde_json::from_value(serde_json::json!({
            "profile": "sandbox", "session": 7, "revision": 1, "phase": "running", "detail": null,
            "agent_grant": "read_only", "input_owner": "agent", "input_lease": null,
            "file_chooser": null, "url": "about:blank", "title": "",
            "viewport_width": 1280, "viewport_height": 800,
            "tabs": [{"id": 2, "url": "https://example.com/", "title": "Example", "active": true}]
        }))
        .unwrap();
        entry.sync_browser(&view, false);
        assert_eq!(entry.tabs.len(), 1);
        assert_eq!(entry.tabs[0].browser.binding.as_ref().unwrap().tab, 2);
        assert_eq!(entry.tabs[0].label(), "Example");
        assert!(entry.browser_closed.is_empty());
    }

    #[test]
    fn preawait_load_cannot_replace_new_user_edits_or_open_state() {
        let mut state = State::default();
        let s = scope(7);
        let token = state.layout_revision;
        state.toggle(s.clone());
        state.commit_width(&s, Some(690.0));
        let record = Record {
            version: VERSION,
            entries: vec![Layout {
                scope: s.clone(),
                width: Some(900.0),
                tabs: vec![Tool::Terminal],
                active: Some(0),
                browser_tabs: Vec::new(),
                chosen: None,
            }],
        };
        assert!(!record.restore(&mut state, token));
        assert!(state.get(&s).unwrap().open);
        assert_eq!(state.get(&s).unwrap().width, Some(690.0));
    }
    #[test]
    fn stale_load_preserves_other_scopes_without_overwriting_the_edited_scope() {
        let mut state = State::default();
        let edited = scope(7);
        let other = scope(8);
        let token = state.layout_revision;
        state.toggle(edited.clone());
        state.commit_width(&edited, Some(690.0));
        let record = Record {
            version: VERSION,
            entries: vec![
                Layout {
                    scope: edited.clone(),
                    width: Some(900.0),
                    tabs: vec![Tool::Terminal],
                    active: Some(0),
                    browser_tabs: Vec::new(),
                    chosen: None,
                },
                Layout {
                    scope: other.clone(),
                    width: Some(712.0),
                    tabs: vec![Tool::Browser],
                    active: Some(0),
                    browser_tabs: Vec::new(),
                    chosen: None,
                },
            ],
        };
        assert!(record.restore(&mut state, token));
        assert_eq!(state.get(&edited).unwrap().width, Some(690.0));
        assert!(state.get(&edited).unwrap().open);
        assert_eq!(state.get(&other).unwrap().width, Some(712.0));
        assert!(!state.get(&other).unwrap().open);
    }
    #[test]
    fn malformed_duplicate_or_authority_like_records_are_rejected_without_replacement() {
        for raw in [
            r#"{"version":999,"entries":[]}"#,
            r#"{"version":2,"entries":[],"session_id":"secret"}"#,
        ] {
            assert!(Record::decode(raw).is_err());
        }
        // Pre-tab layouts are unsupported, like any other old version.
        let old = r#"{"version":1,"entries":[{"scope":{"runtime_id":"r","principal_id":"p","chat_id":7,"project_directory_id":null},"width":null,"section":"git"}]}"#;
        assert!(Record::decode(old).is_err());
        let layout = |tabs: Vec<Tool>, active| Layout {
            scope: scope(7),
            width: None,
            tabs,
            active,
            browser_tabs: Vec::new(),
            chosen: None,
        };
        for bad in [
            layout(vec![Tool::Subagents, Tool::Subagents], None),
            layout(vec![Tool::Browser], Some(1)),
            // Only the record's size bounds how many tabs it keeps.
            layout(vec![Tool::Terminal; MAX_BYTES], None),
        ] {
            let record = Record {
                version: VERSION,
                entries: vec![bad],
            };
            assert!(Record::decode(&serde_json::to_string(&record).unwrap()).is_err());
        }
        let layout = Layout {
            scope: scope(7),
            width: Some(359.0),
            tabs: vec![Tool::Browser],
            active: Some(0),
            browser_tabs: Vec::new(),
            chosen: None,
        };
        let record = Record {
            version: VERSION,
            entries: vec![layout.clone()],
        };
        assert!(Record::decode(&serde_json::to_string(&record).unwrap()).is_err());
        let layout = Layout {
            width: None,
            ..layout
        };
        let record = Record {
            version: VERSION,
            entries: vec![layout.clone(), layout],
        };
        assert!(Record::decode(&serde_json::to_string(&record).unwrap()).is_err());
    }
    #[test]
    fn bounded_layout_does_not_evict_any_mounted_owner() {
        let mut state = State::default();
        for chat in 0..32 {
            let mut owner = scope(chat);
            owner.principal_id = "owner-".repeat(12);
            owner.project_directory_id = Some("p".repeat(64));
            state.toggle(owner.clone());
            for _ in 0..10 {
                state.add(&owner, Tool::Terminal);
            }
        }
        let raw = Record::capture(&state).unwrap();
        assert!(raw.len() <= preferences::MAX_BYTES);
        assert!(!Record::decode(&raw).unwrap().entries.is_empty());
        assert!(Record::decode(&raw).unwrap().entries.len() < MAX_ENTRIES);
        assert_eq!(state.entries.len(), 32);
    }
    #[test]
    fn numeric_owner_is_not_persisted_or_replaced_by_late_cosmetic_restore() {
        let mut owned = scope(7);
        owned.owner = Some(42);
        let mut state = State::default();
        state.toggle(owned.clone());
        state.close(&owned);
        let raw = Record::capture(&state).unwrap();
        assert!(!raw.contains("\"owner\":"));
        let record = Record {
            version: VERSION,
            entries: vec![Layout {
                scope: scope(7),
                width: Some(900.0),
                tabs: vec![Tool::Terminal],
                active: Some(0),
                browser_tabs: Vec::new(),
                chosen: None,
            }],
        };
        let before = state.layout_revision;
        assert!(
            !record.restore(&mut state, before),
            "even a closed visited pane retains its native owner"
        );
        assert_eq!(state.get(&owned).unwrap().scope.owner, Some(42));
        state.toggle(scope(0));
        let raw = Record::capture(&state).unwrap();
        let decoded = Record::decode(&raw).unwrap();
        assert!(decoded.entries.iter().all(|entry| entry.scope.chat_id > 0));
    }
    #[test]
    fn pointer_preview_is_not_a_persistence_revision() {
        let mut state = State::default();
        let s = scope(7);
        state.toggle(s.clone());
        let revision = state.layout_revision;
        for width in 360..900 {
            state.get_mut(&s).unwrap().width = Some(width as f64);
        }
        assert_eq!(state.layout_revision, revision);
        assert!(Record::decode(&Record::capture(&state).unwrap())
            .unwrap()
            .entries[0]
            .width
            .is_none());
        state.commit_width(&s, Some(899.0));
        assert_eq!(state.layout_revision, revision + 1);
    }
}
