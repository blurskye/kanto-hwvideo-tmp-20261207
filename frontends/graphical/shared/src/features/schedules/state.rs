//! Local schedule editors. Refresh/CAS never replaces a mounted unsaved draft.
use super::*;
use crate::features::draft::Activity;

#[derive(Clone)]
pub(super) struct Draft {
    pub id: String,
    pub baseline: Option<ScheduleView>,
    initial: ScheduleDefinition,
    pub definition: ScheduleDefinition,
    pub activity: Activity,
    pub pending: bool,
    pub notice: Option<String>,
    pub conflict: Option<Conflict>,
    pub manual: Option<RunScheduleNow>,
    pub run_conflict: bool,
    pub unconfirmed_save: Option<SaveSchedule>,
    // Renderer-normalized value -> exact observed bytes. The native editor owns
    // Undo ordering; this projection only restores line endings on its events.
    pub prompt_variants: std::collections::BTreeMap<String, String>,
}
/// A new schedule's start, with the editor's fixed answers (mock ScheduleEditor):
/// on, every day at 9:00 in this device's zone, a new chat each run, running by
/// itself with Auto-review, an overlapping run skipped and a missed one run once
/// when the machine is back, and 8 model calls, 16 tool calls, 2 subagents and
/// 5 minutes per run.
pub(super) fn blank_definition() -> ScheduleDefinition {
    ScheduleDefinition {
        name: String::new(),
        prompt: String::new(),
        project_directory_id: None,
        bot_id: None,
        agent_id: None,
        selection: ScheduleSelection::Direct {
            provider_id: String::new(),
            account_id: String::new(),
            model_id: String::new(),
        },
        access_scope: AccessScope::AutoReview,
        timing: ScheduleTiming::Daily {
            timezone: crate::platform::clock::local_time_zone(),
            hour: 9,
            minute: 0,
            ambiguous: AmbiguousTime::Earlier,
            gap: GapTime::Skip,
        },
        overlap: OverlapPolicy::SkipWhileActive,
        missed: MissedPolicy::CatchUp,
        target_chat_id: None,
        approval: ScheduleApproval::RunByItself,
        limits: TaskLimits {
            model_attempts: 8,
            tool_calls: 16,
            parallel_workers: 2,
            elapsed_seconds: 300,
        },
        paused: false,
        workflow: None,
    }
}

impl Draft {
    pub fn new(id: String, view: Option<ScheduleView>) -> Self {
        let definition = view
            .as_ref()
            .map_or_else(blank_definition, |v| v.definition.clone());
        Self::from_parts(id, view, definition)
    }
    /// A new schedule that starts from `definition` (one made for a bot).
    pub fn seeded(id: String, definition: ScheduleDefinition) -> Self {
        Self::from_parts(id, None, definition)
    }
    /// The same schedule as it opened: its saved version, or the new one's start.
    pub fn reopened(&self) -> Self {
        match &self.baseline {
            Some(_) => Self::new(self.id.clone(), self.baseline.clone()),
            None => Self::seeded(self.id.clone(), self.initial.clone()),
        }
    }
    fn from_parts(id: String, view: Option<ScheduleView>, definition: ScheduleDefinition) -> Self {
        let mut prompt_variants = std::collections::BTreeMap::new();
        prompt_variants.insert(display_text(&definition.prompt), definition.prompt.clone());
        Self {
            id,
            baseline: view,
            initial: definition.clone(),
            definition,
            activity: Default::default(),
            pending: false,
            notice: None,
            conflict: None,
            manual: None,
            run_conflict: false,
            unconfirmed_save: None,
            prompt_variants,
        }
    }
    pub fn revision(&self) -> i64 {
        self.baseline.as_ref().map(|v| v.revision).unwrap_or(0)
    }
    /// The save for this draft, or what it still needs.
    pub fn request(&self) -> Result<SaveSchedule, String> {
        let definition = &self.definition;
        let no_model = matches!(&definition.selection, ScheduleSelection::Direct { model_id, .. } if model_id.is_empty());
        // A bot's schedule runs on the bot's own model.
        if definition.bot_id.is_none() && no_model {
            return Err("Choose a model.".into());
        }
        if matches!(definition.timing, ScheduleTiming::Once { at: 0, .. }) {
            return Err("Choose a valid day and time.".into());
        }
        Ok(SaveSchedule {
            id: self.id.clone(),
            expected_revision: self.revision(),
            definition: definition.clone(),
        })
    }
    pub fn dirty(&self) -> bool {
        self.definition != self.initial
    }
    pub fn definition_changed(&self) -> bool {
        self.request().map_or(true, |request| {
            self.baseline
                .as_ref()
                .is_none_or(|view| view.definition != request.definition)
        })
    }
    /// The saved version becomes the clean snapshot; newer input stays.
    pub fn accepted(&mut self, view: ScheduleView) {
        self.initial = view.definition.clone();
        self.update_baseline(view);
    }
    pub fn paused(&mut self, view: ScheduleView) {
        self.definition.paused = view.definition.paused;
        self.initial.paused = view.definition.paused;
        self.update_baseline(view);
    }
    pub fn update_baseline(&mut self, view: ScheduleView) {
        self.baseline = Some(view);
        self.run_conflict = false;
        self.pending = false;
        self.unconfirmed_save = None;
        self.notice = None;
    }
    pub fn changed(&mut self) {
        self.activity.edited();
    }
    pub fn observe_prompt(&mut self, normalized: String) {
        let exact = self
            .prompt_variants
            .get(&normalized)
            .cloned()
            .unwrap_or_else(|| input_text(&self.definition.prompt, &normalized));
        self.prompt_variants.insert(normalized, exact.clone());
        self.definition.prompt = exact;
        self.changed();
    }
}
#[derive(Clone)]
pub(super) struct Conflict {
    pub latest: ScheduleView,
    pub local: ScheduleDefinition,
    pub merged: ScheduleDefinition,
    pub fields: Vec<&'static str>,
}
impl Conflict {
    pub fn new(base: &ScheduleDefinition, local: ScheduleDefinition, latest: ScheduleView) -> Self {
        let mut merged = latest.definition.clone();
        let mut fields = Vec::new();
        macro_rules! merge {
            ($field:ident) => {
                if local.$field != base.$field {
                    if latest.definition.$field == base.$field
                        || latest.definition.$field == local.$field
                    {
                        merged.$field = local.$field.clone();
                    } else {
                        fields.push(stringify!($field));
                    }
                }
            };
        }
        merge!(name);
        merge!(prompt);
        merge!(project_directory_id);
        merge!(bot_id);
        merge!(agent_id);
        merge!(selection);
        merge!(access_scope);
        merge!(timing);
        merge!(overlap);
        merge!(missed);
        merge!(limits);
        merge!(paused);
        Self {
            latest,
            local,
            merged,
            fields,
        }
    }
    pub fn without_baseline(local: ScheduleDefinition, latest: ScheduleView) -> Self {
        let mut fields = Vec::new();
        macro_rules! compare {($($field:ident),*)=>{$(if local.$field!=latest.definition.$field {fields.push(stringify!($field));})*};}
        compare!(
            name,
            prompt,
            project_directory_id,
            bot_id,
            agent_id,
            selection,
            access_scope,
            timing,
            overlap,
            missed,
            limits,
            paused
        );
        Self {
            merged: latest.definition.clone(),
            latest,
            local,
            fields,
        }
    }
    pub fn choose(&mut self, field: &str, local: bool) {
        macro_rules! choose {($($f:ident),*)=>{match field {$ (stringify!($f)=>self.merged.$f=if local {self.local.$f.clone()} else {self.latest.definition.$f.clone()},)* _=>return}};}
        choose!(
            name,
            prompt,
            project_directory_id,
            bot_id,
            agent_id,
            selection,
            access_scope,
            timing,
            overlap,
            missed,
            limits,
            paused
        );
        self.fields.retain(|f| *f != field);
    }
}
/// A browser textarea exposes normalized LF. Preserve an unchanged loaded CRLF
/// buffer byte-for-byte; on a real edit retain unchanged prefix/suffix bytes and
/// use the existing line-ending convention only for newly inserted line breaks.
pub(super) fn display_text(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}
pub(super) fn input_text(old: &str, new: &str) -> String {
    let normalized = display_text(old);
    if normalized == new {
        return old.to_owned();
    }
    if !old.contains('\r') {
        return new.to_owned();
    }
    let old_chars: Vec<char> = normalized.chars().collect();
    let new_chars: Vec<char> = new.chars().collect();
    let prefix = old_chars
        .iter()
        .zip(&new_chars)
        .take_while(|(a, b)| a == b)
        .count();
    let suffix = old_chars[prefix..]
        .iter()
        .rev()
        .zip(new_chars[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let mut offsets = vec![0];
    let mut iter = old.char_indices().peekable();
    while let Some((offset, ch)) = iter.next() {
        let mut end = offset + ch.len_utf8();
        if ch == '\r' && iter.peek().is_some_and(|(_, c)| *c == '\n') {
            end = iter.next().unwrap().0 + 1;
        }
        offsets.push(end);
    }
    let start = offsets[prefix];
    let end = offsets[old_chars.len() - suffix];
    let inserted = new_chars[prefix..new_chars.len() - suffix]
        .iter()
        .collect::<String>();
    let inserted = if old.contains("\r\n") {
        inserted.replace('\n', "\r\n")
    } else {
        inserted.replace('\n', "\r")
    };
    format!("{}{}{}", &old[..start], inserted, &old[end..])
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_crlf_trailing_lines_and_no_edit_normalization_preserved() {
        let old = " α\r\n你好\n\n";
        assert_eq!(input_text(old, " α\n你好\n\n"), old);
        assert_eq!(input_text(old, " α\n你们好\n\n"), " α\r\n你们好\n\n");
        assert_eq!(input_text(old, " β\n你好\n\n"), " β\r\n你好\n\n");
    }
    #[test]
    fn conflict_merges_only_disjoint_fields_with_explicit_choice_for_prompt() {
        let draft = Draft::new("id".into(), None);
        let base = draft.definition.clone();
        let mut local = base.clone();
        local.prompt = "local\r\n".into();
        local.name = "changed locally".into();
        let mut durable = base.clone();
        durable.prompt = "remote α\n".into();
        durable.paused = false;
        let latest = ScheduleView {
            id: "id".into(),
            revision: 2,
            definition: durable.clone(),
            retired: false,
            next_at: None,
            last: None,
            support_reason: None,
        };
        let mut conflict = Conflict::new(&base, local.clone(), latest);
        assert_eq!(conflict.fields, vec!["prompt"]);
        assert_eq!(conflict.merged.name, local.name);
        assert!(!conflict.merged.paused);
        conflict.choose("prompt", true);
        assert!(conflict.fields.is_empty());
        assert_eq!(conflict.merged.prompt, local.prompt);
    }
    #[test]
    fn lost_create_ack_keeps_original_save_and_requires_explicit_unknown_base_resolution() {
        let mut draft = Draft::new("id".into(), None);
        let mut initial = draft.definition.clone();
        initial.name = "Original".into();
        initial.prompt = "original\r\n".into();
        draft.unconfirmed_save = Some(SaveSchedule {
            id: "id".into(),
            expected_revision: 0,
            definition: initial.clone(),
        });
        draft.definition.prompt = "newer local α\r\n".into();
        draft.changed();
        assert_eq!(
            draft.unconfirmed_save.as_ref().unwrap().definition.prompt,
            "original\r\n"
        );
        let latest = ScheduleView {
            id: "id".into(),
            revision: 2,
            definition: initial.clone(),
            retired: false,
            next_at: None,
            last: None,
            support_reason: None,
        };
        let mut conflict = Conflict::without_baseline(draft.definition.clone(), latest);
        assert!(conflict.fields.contains(&"prompt"));
        assert_eq!(conflict.merged.prompt, initial.prompt);
        conflict.choose("prompt", true);
        assert_eq!(conflict.merged.prompt, "newer local α\r\n");
    }
    #[test]
    fn native_undo_events_restore_exact_previously_observed_mixed_line_endings() {
        let mut draft = Draft::new("id".into(), None);
        draft.definition.prompt = "α\r\nβ\nγ\r".into();
        draft.prompt_variants.insert(
            display_text(&draft.definition.prompt),
            draft.definition.prompt.clone(),
        );
        draft.observe_prompt("α\nB\nγ\n".into());
        let intermediate = draft.definition.prompt.clone();
        draft.observe_prompt("α\nBγ\n".into());
        draft.observe_prompt("α\nB\nγ\n".into());
        assert_eq!(draft.definition.prompt, intermediate);
        draft.observe_prompt("α\nβ\nγ\n".into());
        assert_eq!(draft.definition.prompt, "α\r\nβ\nγ\r");
    }
    #[test]
    fn acknowledgement_preserves_newer_typing_ime_and_unknown_manual_identity() {
        let mut draft = Draft::new("id".into(), None);
        draft.manual = Some(RunScheduleNow {
            target: ScheduleMutation {
                id: "id".into(),
                expected_revision: 1,
            },
            operation_id: "same-unknown".into(),
        });
        draft.definition.selection = ScheduleSelection::Direct {
            provider_id: "openai".into(),
            account_id: "work".into(),
            model_id: "gpt".into(),
        };
        let submitted = draft.request().unwrap();
        let token = draft.activity.edit.clone();
        draft.definition.prompt = "newer α\r\n".into();
        draft.changed();
        draft.activity.composition(true);
        let saved = ScheduleView {
            id: "id".into(),
            revision: 1,
            definition: submitted.definition.clone(),
            retired: false,
            next_at: None,
            last: None,
            support_reason: None,
        };
        draft.accepted(saved);
        assert_eq!(draft.definition.prompt, "newer α\r\n");
        assert!(draft.dirty());
        assert!(draft.definition_changed());
        assert!(draft.activity.composing);
        assert!(!draft.activity.accepts(&token));
        assert_eq!(draft.manual.as_ref().unwrap().operation_id, "same-unknown");

        draft.definition.prompt.clear();
        assert!(!draft.dirty());
        assert!(!draft.definition_changed());
    }
    #[test]
    fn new_schedule_starts_on_with_the_fixed_answers_and_needs_a_model() {
        let draft = Draft::new("id".into(), None);
        let d = &draft.definition;
        assert!(!d.paused);
        assert!(d.approval == ScheduleApproval::RunByItself);
        assert!(d.access_scope == AccessScope::AutoReview);
        assert!(d.overlap == OverlapPolicy::SkipWhileActive);
        assert!(d.missed == MissedPolicy::CatchUp);
        assert!(d.target_chat_id.is_none());
        assert!(
            d.limits
                == TaskLimits {
                    model_attempts: 8,
                    tool_calls: 16,
                    parallel_workers: 2,
                    elapsed_seconds: 300,
                }
        );
        assert_eq!(draft.request().err().as_deref(), Some("Choose a model."));
        let mut once = draft.clone();
        once.definition.selection = ScheduleSelection::Direct {
            provider_id: "openai".into(),
            account_id: "work".into(),
            model_id: "gpt".into(),
        };
        assert!(once.request().is_ok());
        once.definition.timing = ScheduleTiming::Once {
            at: 0,
            timezone: "UTC".into(),
        };
        assert_eq!(
            once.request().err().as_deref(),
            Some("Choose a valid day and time.")
        );
    }

    #[test]
    fn a_schedule_made_for_a_bot_starts_with_it_and_discard_keeps_it() {
        let mut seed = blank_definition();
        seed.bot_id = Some("ivy".into());
        let mut draft = Draft::seeded("id".into(), seed);
        assert!(!draft.dirty());
        draft.definition.name = "Morning check".into();
        draft.changed();
        assert!(draft.dirty());
        let reopened = draft.reopened();
        assert_eq!(reopened.definition.bot_id.as_deref(), Some("ivy"));
        assert!(reopened.definition.name.is_empty());
        assert!(!reopened.dirty());
    }
}
