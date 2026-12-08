use crate::features::{draft::Activity, run_view::Source};
use kanto_contracts::connectors::*;
#[derive(Clone, PartialEq)]
pub(super) struct GrantDraft {
    pub id: Option<String>,
    pub revision: Option<i64>,
    pub restrictions: ConnectorRestrictions,
    pub limits: [String; 3],
}
impl GrantDraft {
    pub fn new(destination: ExternalDestination) -> Self {
        Self {
            id: None,
            revision: None,
            restrictions: ConnectorRestrictions {
                destination,
                sender_id: String::new(),
                project_directory_id: None,
                inference: ExactInference {
                    provider_id: String::new(),
                    account_id: String::new(),
                    model_id: String::new(),
                },
                tools: Default::default(),
                limits: kanto_contracts::tasks::TaskLimits {
                    model_attempts: 0,
                    tool_calls: 0,
                    parallel_workers: 0,
                    elapsed_seconds: 0,
                },
            },
            limits: Default::default(),
        }
    }
    pub fn saved(view: &SenderGrantView) -> Self {
        let mut draft = Self::new(view.restrictions.destination.clone());
        draft.id = Some(view.id.clone());
        draft.revision = Some(view.revision);
        draft.restrictions = view.restrictions.clone();
        draft.limits = [
            view.restrictions.limits.model_attempts.to_string(),
            view.restrictions.limits.tool_calls.to_string(),
            view.restrictions.limits.elapsed_seconds.to_string(),
        ];
        draft
    }
    pub fn request(&self, connection: ConnectorRevision) -> Result<SaveSenderGrant, String> {
        let mut restrictions = self.restrictions.clone();
        restrictions.limits.model_attempts = self.limits[0]
            .parse()
            .map_err(|_| "Enter how many model calls it may make.")?;
        restrictions.limits.tool_calls = self.limits[1]
            .parse()
            .map_err(|_| "Enter how many tool calls it may make.")?;
        restrictions.limits.elapsed_seconds = self.limits[2]
            .parse()
            .map_err(|_| "Enter a time limit in seconds.")?;
        restrictions.validate().map_err(|e| e.to_string())?;
        Ok(SaveSenderGrant {
            connection,
            expected_revision: self.revision,
            restrictions,
            confirmed: true,
        })
    }
}
#[derive(Default)]
pub(super) struct GrantState {
    pub rows: Vec<SenderGrantView>,
    pub after: Option<String>,
    pub more: bool,
    pub loaded_for: Option<String>,
    pub loaded_source: Option<Source>,
    pub loaded_revision: Option<i64>,
    pub pending_source: Option<Source>,
    pub draft: Option<GrantDraft>,
    pub baseline: Option<GrantDraft>,
    pub source: Option<Source>,
    pub connection: Option<ConnectorRevision>,
    pub activity: Activity,
    pub generation: u64,
    pub pending: bool,
    pub notice: Option<String>,
    pub uncertain: Option<SaveSenderGrant>,
}
impl GrantState {
    pub fn invalidate_rows(&mut self) {
        self.loaded_for = None;
        self.loaded_revision = None;
        self.loaded_source = None;
        self.more = false;
        self.after = None;
    }
    pub fn edited(&mut self, f: impl FnOnce(&mut GrantDraft)) {
        if let Some(d) = &mut self.draft {
            f(d);
            self.activity.edited();
        }
    }
    pub fn dirty(&self) -> bool {
        self.draft != self.baseline
    }
    pub fn acknowledge(
        &mut self,
        receipt: SenderGrantReceipt,
        generation: u64,
        edit: &crate::features::draft::Edit,
    ) -> bool {
        let differs_from_accepted = self.uncertain.as_ref().is_some_and(|r| {
            self.draft
                .as_ref()
                .and_then(|d| d.request(r.connection.clone()).ok())
                .as_ref()
                != Some(r)
        });
        if self.generation != generation {
            return false;
        }
        let matches = self.activity.accepts(edit) && !differs_from_accepted;
        let accepted = self.uncertain.take();
        if let Some(d) = &mut self.draft {
            d.id = Some(receipt.id.clone());
            d.revision = Some(receipt.revision);
        }
        if matches {
            self.baseline = self.draft.clone();
        } else if let Some(request) = accepted {
            let mut baseline = GrantDraft::new(request.restrictions.destination.clone());
            baseline.id = Some(receipt.id);
            baseline.revision = Some(receipt.revision);
            baseline.limits = [
                request.restrictions.limits.model_attempts.to_string(),
                request.restrictions.limits.tool_calls.to_string(),
                request.restrictions.limits.elapsed_seconds.to_string(),
            ];
            baseline.restrictions = request.restrictions;
            self.baseline = Some(baseline);
        }
        matches
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mutation_invalidates_saved_rows_without_discarding_a_separate_draft() {
        let mut state = GrantState::default();
        state.loaded_for = Some("connection".into());
        state.loaded_revision = Some(3);
        state.more = true;
        state.after = Some("old cursor".into());
        let draft = GrantDraft::new(ExternalDestination {
            source_id: "a".into(),
            conversation_id: "b".into(),
            thread_id: None,
            direct: false,
        });
        state.draft = Some(draft.clone());
        state.invalidate_rows();
        assert!(state.loaded_for.is_none());
        assert!(state.loaded_revision.is_none());
        assert!(!state.more);
        assert!(state.after.is_none());
        assert!(state.draft == Some(draft));
    }
    #[test]
    fn same_text_after_a_b_a_is_not_a_matching_grant_ack() {
        let mut state = GrantState::default();
        state.draft = Some(GrantDraft::new(ExternalDestination {
            source_id: "a".into(),
            conversation_id: "b".into(),
            thread_id: None,
            direct: false,
        }));
        let edit = state.activity.edit.clone();
        state.edited(|d| d.restrictions.inference.model_id = "保持\r\n👩‍💻\n".into());
        state.edited(|d| d.restrictions.inference.model_id.clear());
        assert!(!state.acknowledge(
            SenderGrantReceipt {
                id: "grant".into(),
                revision: 1
            },
            0,
            &edit
        ));
    }
    #[test]
    fn new_grant_requires_explicit_bounds_and_reconciled_old_intent_cannot_ack_new_edits() {
        let mut d = GrantDraft::new(ExternalDestination {
            source_id: "a".into(),
            conversation_id: "b".into(),
            thread_id: None,
            direct: false,
        });
        let connection = ConnectorRevision {
            id: "connection".into(),
            expected_revision: 1,
        };
        assert!(d.request(connection.clone()).is_err());
        d.restrictions.sender_id = "42".into();
        d.restrictions.inference = ExactInference {
            provider_id: "p".into(),
            account_id: "a".into(),
            model_id: "m".into(),
        };
        d.limits = ["2".into(), "0".into(), "30".into()];
        let request = d.request(connection).unwrap();
        let mut state = GrantState::default();
        state.draft = Some(d);
        state.uncertain = Some(request);
        state.edited(|d| d.restrictions.inference.model_id = "new exact model".into());
        let current_edit = state.activity.edit.clone();
        assert!(!state.acknowledge(
            SenderGrantReceipt {
                id: "grant".into(),
                revision: 1
            },
            0,
            &current_edit
        ));
        assert_eq!(
            state
                .draft
                .as_ref()
                .unwrap()
                .restrictions
                .inference
                .model_id,
            "new exact model"
        );
        assert!(state.uncertain.is_none());
        assert!(state.dirty());
        let next = state
            .draft
            .as_ref()
            .unwrap()
            .request(ConnectorRevision {
                id: "connection".into(),
                expected_revision: 1,
            })
            .unwrap();
        assert_eq!(next.expected_revision, Some(1));
        assert_eq!(next.restrictions.inference.model_id, "new exact model");
    }
    #[test]
    fn pending_or_refreshed_grants_never_rewrite_exact_mounted_fields() {
        let mut state = GrantState::default();
        let mut d = GrantDraft::new(ExternalDestination {
            source_id: "a".into(),
            conversation_id: "b".into(),
            thread_id: None,
            direct: false,
        });
        d.restrictions.inference.model_id = "保持\r\n👩‍💻\n".into();
        d.limits[0] = "01".into();
        state.draft = Some(d.clone());
        state.pending = true;
        state.rows.clear();
        assert_eq!(
            state
                .draft
                .as_ref()
                .unwrap()
                .restrictions
                .inference
                .model_id
                .as_bytes(),
            d.restrictions.inference.model_id.as_bytes()
        );
        let edit = state.activity.edit.clone();
        assert!(state.acknowledge(
            SenderGrantReceipt {
                id: "grant".into(),
                revision: 1
            },
            0,
            &edit
        ));
        assert_eq!(state.draft.unwrap().limits, d.limits);
    }
}
