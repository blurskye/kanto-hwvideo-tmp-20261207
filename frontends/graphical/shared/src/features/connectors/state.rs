//! Mounted drafts and request/edit identity; no credentials in this state or storage.
use crate::features::{draft::Activity, run_view::Source};
use kanto_contracts::{bots::Bot, connectors::*};
#[derive(Clone, PartialEq)]
pub(super) struct Editor {
    pub id: Option<String>,
    pub revision: Option<i64>,
    pub draft: ConnectorDraft,
    pub senders: String,
}
impl Editor {
    pub fn new() -> Self {
        Self {
            id: None,
            revision: None,
            draft: ConnectorDraft {
                service: ConnectorService::Discord,
                label: String::new(),
                bot_id: String::new(),
                access: Default::default(),
            },
            senders: String::new(),
        }
    }
    pub fn from_view(view: &ConnectorView) -> Self {
        Self {
            id: Some(view.definition.id.clone()),
            revision: Some(view.definition.revision),
            draft: view.definition.draft.clone(),
            senders: view.definition.draft.access.sender_ids.join("\n"),
        }
    }
    /// Someone sent the pairing code: they may message the bot from that chat.
    pub fn add_pair(&mut self, candidate: &ConnectorPairCandidate) {
        let mut people = sender_lines(&self.senders);
        if !people.contains(&candidate.sender_id) {
            people.push(candidate.sender_id.clone());
            self.senders = people.join("\n");
        }
        if !self
            .draft
            .access
            .destinations
            .contains(&candidate.destination)
        {
            self.draft
                .access
                .destinations
                .push(candidate.destination.clone());
        }
    }
    /// Take a person off before saving, with the chats only they paired from.
    pub fn remove_person(&mut self, sender: &str, paired: &[ConnectorPairCandidate]) {
        self.senders = sender_lines(&self.senders)
            .into_iter()
            .filter(|person| person != sender)
            .collect::<Vec<_>>()
            .join("\n");
        for candidate in paired
            .iter()
            .filter(|candidate| candidate.sender_id == sender)
        {
            let shared = paired.iter().any(|other| {
                other.sender_id != sender && other.destination == candidate.destination
            });
            if !shared {
                self.draft
                    .access
                    .destinations
                    .retain(|destination| destination != &candidate.destination);
            }
        }
    }
    pub fn request_draft(&self) -> ConnectorDraft {
        let mut draft = self.draft.clone();
        draft.access.sender_ids = sender_lines(&self.senders);
        draft
    }
}
fn sender_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}
/// Add connection's pairing: the code while it lasts and who sent it. The
/// code lives only here, never in settings or diagnostics.
#[derive(Default)]
pub(super) struct Pairing {
    pub code: Option<String>,
    pub failed: bool,
    pub expired: bool,
    pub found: Vec<ConnectorPairCandidate>,
    pub removed: Vec<String>,
}
pub(super) struct PanelState {
    pub items: Vec<ConnectorView>,
    pub bots: Vec<Bot>,
    pub loaded: bool,
    pub loading: bool,
    pub refresh_again: bool,
    pub generation: u64,
    pub editor: Option<Editor>,
    pub baseline: Option<Editor>,
    pub editor_source: Option<Source>,
    pub activity: Activity,
    pub save_operation: Option<(crate::features::draft::Edit, String)>,
    /// The last save didn't land, so Add connection stays on this step.
    pub save_failed: bool,
    pub pending: bool,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub events: Vec<ConnectorActivity>,
    pub cursor: i64,
    pub has_more: bool,
    pub selected_destination: usize,
    pub test_text: String,
    pub test_operation: Option<String>,
    pub test_delivery: Option<DeliveryView>,
    pub test_source: Option<Source>,
    pub confirmation: Option<Confirm>,
}
impl Default for PanelState {
    fn default() -> Self {
        Self {
            items: vec![],
            bots: vec![],
            loaded: false,
            loading: false,
            refresh_again: false,
            generation: 0,
            editor: None,
            baseline: None,
            editor_source: None,
            activity: Default::default(),
            save_operation: None,
            save_failed: false,
            pending: false,
            error: None,
            notice: None,
            events: vec![],
            cursor: 0,
            has_more: false,
            selected_destination: 0,
            test_text: String::new(),
            test_operation: None,
            test_delivery: None,
            test_source: None,
            confirmation: None,
        }
    }
}
#[derive(Clone)]
pub(super) enum Confirm {
    Select(Option<ConnectorView>),
    New(ConnectorService),
    Resolve(ConnectorView),
    Bind(ConnectorView),
    Lifecycle(ConnectorView, LifecycleAction),
    Test(TestConnectorMessage),
}
impl Confirm {
    pub fn test_id(&self) -> Option<&str> {
        match self {
            Self::Test(request) => Some(&request.operation_id),
            _ => None,
        }
    }
}
impl PanelState {
    pub fn publish_snapshot(&mut self, mut items: Vec<ConnectorView>, bots: Vec<Bot>) {
        for item in &mut items {
            if let Some(newer) = self.items.iter().find(|old| {
                old.definition.id == item.definition.id
                    && (old.definition.revision > item.definition.revision
                        || (old.binding.bot_id == item.binding.bot_id
                            && old.binding.revision > item.binding.revision))
            }) {
                *item = newer.clone();
            }
        }
        self.items = items;
        self.bots = bots;
        self.loaded = true;
    }
    pub fn dirty(&self) -> bool {
        self.editor != self.baseline
    }
    pub fn saved_connection(&self, id: &str) -> Option<&ConnectorView> {
        self.items
            .iter()
            .find(|view| view.definition.id == id && view.status != ConnectorStatus::Retired)
    }
    pub fn editor_current(&self) -> bool {
        self.editor_source
            .as_ref()
            .is_some_and(Source::runtime_current)
    }
    pub fn new_connection(&mut self, service: ConnectorService, source: Source) {
        self.select(None, source);
        if let Some(editor) = &mut self.editor {
            editor.draft.service = service;
        }
        self.baseline = self.editor.clone();
    }
    pub fn select(&mut self, view: Option<ConnectorView>, source: Source) {
        let editor = view.as_ref().map_or_else(Editor::new, Editor::from_view);
        self.editor = Some(editor.clone());
        self.baseline = Some(editor);
        self.editor_source = Some(source);
        self.generation = self.generation.wrapping_add(1);
        self.activity.edited();
        self.save_operation = None;
        self.save_failed = false;
        self.error = None;
        self.events.clear();
        self.cursor = 0;
        self.has_more = false;
        self.confirmation = None;
        self.selected_destination = 0;
        if self.test_operation.is_none() {
            self.test_text.clear();
        }
    }
    pub fn edit(&mut self, f: impl FnOnce(&mut Editor)) {
        if let Some(editor) = &mut self.editor {
            f(editor);
            self.activity.edited();
        }
    }
    pub fn acknowledge_saved(
        &mut self,
        view: &ConnectorView,
        submitted: &Editor,
        edit: &crate::features::draft::Edit,
    ) {
        let newer_config = self.items.iter().any(|old| {
            old.definition.id == view.definition.id
                && old.definition.revision > view.definition.revision
        });
        let newer_fact = self.items.iter().any(|old| {
            old.definition.id == view.definition.id
                && (old.definition.revision > view.definition.revision
                    || (old.binding.bot_id == view.binding.bot_id
                        && old.binding.revision > view.binding.revision))
        });
        if let Some(old) = self
            .items
            .iter_mut()
            .find(|old| old.definition.id == view.definition.id)
        {
            if !newer_fact {
                *old = view.clone();
            }
        } else {
            self.items.push(view.clone());
        }
        let untouched = self.activity.accepts(edit);
        let mut baseline = submitted.clone();
        baseline.id = Some(view.definition.id.clone());
        baseline.revision = Some(view.definition.revision);
        baseline.draft.access.sender_ids = view.definition.draft.access.sender_ids.clone();
        if let Some(editor) = &mut self.editor {
            editor.id = baseline.id.clone();
            editor.revision = baseline.revision;
            editor.draft.access.sender_ids = baseline.draft.access.sender_ids.clone();
        }
        self.baseline = Some(baseline);
        self.save_operation = None;
        self.error = None;
        if newer_config {
            self.notice =
                Some("Saved, but it changed again elsewhere. Compare before saving.".into());
        } else if !untouched {
            self.notice = Some("Saved. Your later edits were kept.".into());
        }
    }
    pub fn resolve_compared_revision(&mut self, view: &ConnectorView) -> bool {
        if !self.editor.as_ref().is_some_and(|e| {
            e.id.as_ref() == Some(&view.definition.id)
                && e.draft.service == view.definition.draft.service
                && e.revision.is_some_and(|r| r < view.definition.revision)
        }) {
            return false;
        }
        if let Some(editor) = &mut self.editor {
            editor.revision = Some(view.definition.revision);
        }
        self.baseline = Some(Editor::from_view(view));
        self.activity.edited();
        self.save_operation = None;
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refresh_never_replaces_an_unsaved_unicode_crlf_editor() {
        let mut state = PanelState::default();
        let mut editor = Editor::new();
        editor.draft.label = "日本語\r\n保持\n".into();
        state.editor = Some(editor.clone());
        let edit = state.activity.edit.clone();
        state.publish_snapshot(vec![], vec![]);
        assert_eq!(state.activity.edit, edit);
        assert!(state.loaded);
        assert_eq!(
            state.editor.unwrap().draft.label.as_bytes(),
            editor.draft.label.as_bytes()
        );
    }
    #[test]
    fn conflict_comparison_changes_only_expected_revision_not_retained_bytes_or_grants() {
        let mut state = PanelState::default();
        let mut editor = Editor::new();
        editor.id = Some("c".into());
        editor.revision = Some(1);
        editor.draft.label = "日本語\r\n保持\n".into();
        editor.senders = "42\r\n43\n".into();
        let original = editor.clone();
        state.editor = Some(editor);
        let view = ConnectorView {
            definition: ConnectorDefinition {
                id: "c".into(),
                revision: 2,
                draft: ConnectorDraft {
                    label: "Other client".into(),
                    ..original.draft.clone()
                },
            },
            status: ConnectorStatus::Saved,
            binding: BotConnectorBinding {
                bot_id: "bot".into(),
                revision: 0,
                connection_id: None,
            },
            credential_configured: true,
            platform_identity: None,
            last_activity_at: None,
            explanation: String::new(),
        };
        assert!(state.resolve_compared_revision(&view));
        let retained = state.editor.unwrap();
        assert_eq!(retained.revision, Some(2));
        assert_eq!(retained.draft, original.draft);
        assert_eq!(retained.senders.as_bytes(), original.senders.as_bytes());
    }
    #[test]
    fn save_ack_preserves_editor_bytes_and_never_rolls_back_newer_saved_facts() {
        let mut state = PanelState::default();
        let mut editor = Editor::new();
        editor.draft.label = "日本語\r\n保持\n".into();
        editor.senders = "42\r\n43\n".into();
        let original = editor.clone();
        state.editor = Some(editor);
        let view = ConnectorView {
            definition: ConnectorDefinition {
                id: "c".into(),
                revision: 1,
                draft: original.request_draft(),
            },
            status: ConnectorStatus::Saved,
            binding: BotConnectorBinding {
                bot_id: "bot".into(),
                revision: 0,
                connection_id: None,
            },
            credential_configured: true,
            platform_identity: None,
            last_activity_at: None,
            explanation: String::new(),
        };
        let mut newer = view.clone();
        newer.definition.revision = 3;
        newer.definition.draft.label = "Another client".into();
        state.items.push(newer);
        let edit = state.activity.edit.clone();
        state.acknowledge_saved(&view, &original, &edit);
        assert_eq!(state.items[0].definition.revision, 3);
        let retained = state.editor.unwrap();
        assert_eq!(retained.senders.as_bytes(), original.senders.as_bytes());
        assert_eq!(
            retained.draft.label.as_bytes(),
            original.draft.label.as_bytes()
        );
    }
    #[test]
    fn reassignment_accepts_the_new_bots_independent_binding_revision() {
        let mut state = PanelState::default();
        let mut editor = Editor::new();
        editor.draft.bot_id = "a".into();
        let old = ConnectorView {
            definition: ConnectorDefinition {
                id: "c".into(),
                revision: 1,
                draft: editor.draft.clone(),
            },
            status: ConnectorStatus::Saved,
            binding: BotConnectorBinding {
                bot_id: "a".into(),
                revision: 5,
                connection_id: Some("c".into()),
            },
            credential_configured: true,
            platform_identity: None,
            last_activity_at: None,
            explanation: String::new(),
        };
        let mut saved = old.clone();
        saved.definition.revision = 2;
        saved.definition.draft.bot_id = "b".into();
        saved.binding.bot_id = "b".into();
        saved.binding.revision = 0;
        saved.binding.connection_id = None;
        state.items = vec![old.clone()];
        let editor = Editor::from_view(&saved);
        state.editor = Some(editor.clone());
        let edit = state.activity.edit.clone();
        state.acknowledge_saved(&saved, &editor, &edit);
        assert_eq!(state.items, vec![saved.clone()]);
        state.items = vec![old];
        state.publish_snapshot(vec![saved.clone()], vec![]);
        assert_eq!(state.items, vec![saved.clone()]);
        state.publish_snapshot(vec![saved.clone()], vec![]);
        assert_eq!(state.items, vec![saved]);
    }
    #[test]
    fn a_b_a_equal_text_is_not_the_same_ack_target() {
        let mut state = PanelState::default();
        let mut editor = Editor::new();
        editor.draft.label = "a".into();
        state.editor = Some(editor);
        let edit = state.activity.edit.clone();
        state.edit(|e| e.draft.label = "b".into());
        state.edit(|e| e.draft.label = "a".into());
        assert!(!state.activity.accepts(&edit));
    }

    #[test]
    fn a_paired_person_brings_their_chat_and_removing_them_keeps_a_shared_one() {
        let chat = |id: &str, direct: bool| ExternalDestination {
            source_id: id.into(),
            conversation_id: id.into(),
            thread_id: None,
            direct,
        };
        let found = vec![
            ConnectorPairCandidate {
                sender_id: "1".into(),
                destination: chat("1", true),
            },
            ConnectorPairCandidate {
                sender_id: "1".into(),
                destination: chat("group", false),
            },
            ConnectorPairCandidate {
                sender_id: "2".into(),
                destination: chat("group", false),
            },
        ];
        let mut editor = Editor::new();
        editor.senders = "9".into();
        for candidate in &found {
            editor.add_pair(candidate);
        }
        assert_eq!(editor.request_draft().access.sender_ids, ["9", "1", "2"]);
        assert_eq!(
            editor.draft.access.destinations,
            [chat("1", true), chat("group", false)]
        );
        editor.remove_person("1", &found);
        assert_eq!(editor.request_draft().access.sender_ids, ["9", "2"]);
        assert_eq!(editor.draft.access.destinations, [chat("group", false)]);
    }
}
