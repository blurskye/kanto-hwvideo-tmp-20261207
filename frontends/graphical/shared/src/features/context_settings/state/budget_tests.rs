//! Ordinary-chat budget regressions for the real retained Draft.
use super::*;
use kanto_contracts::configuration::{CompactionMode, OrdinaryChatBudget, StoredAgent};

fn limits() -> OrdinaryChatBudget {
    OrdinaryChatBudget {
        model_attempts: 13,
        tool_calls: 0,
        elapsed_seconds: 71,
    }
}
fn base(policy: Option<OrdinaryChatBudget>) -> Configuration {
    let mut value = Configuration {
        revision: 7,
        machine_name: Some("Machine 日本".into()),
        ..Default::default()
    };
    value.preferences.chat_budget = policy;
    value.set_primary_agent_prompt_text("  日本語 e\u{301}\r\nlast\n".into());
    value.preferences.display_name = "Unrelated identity".into();
    value.preferences.composer_motion = false;
    value.preferences.subagents_enabled = false;
    value.preferences.instruction_bundles =
        vec![kanto_contracts::extension_settings::ExtensionRef {
            id: "explicit-bundle".into(),
            revision: 17,
        }];
    value.agents = vec![StoredAgent {
        tools: None,
        id: "disabled-profile".into(),
        name: "Independent profile".into(),
        is_main_agent: false,
        is_subagent: false,
        description: "Keep disabled".into(),
        icon: String::new(),
        provider: "exact-account".into(),
        model: "exact-model".into(),
        default_thinking_variant: "xhigh".into(),
        prompt: "Profile 日本\r\n\n".into(),
        tail: Some(TailFile {
            path: "notes/日本.md".into(),
            every_turns: 19,
        }),
        model_selection: None,
    }];
    value.default_runtime = Some(
        kanto_contracts::conversations::sessions::DefaultRuntimeSelection {
            agent_id: "disabled-profile".into(),
            provider_id: "exact-account".into(),
            model_id: "exact-model".into(),
            thinking_variant: kanto_contracts::providers::ThinkingVariant::XHigh,
            model_selection: None,
        },
    );
    value
}
fn choose(draft: &mut Draft) {
    draft.chat_budget = BudgetDraft::new(Some(limits()));
    draft.edited();
}
fn comparison(draft: &Draft, saved: Configuration) -> Reviewed {
    Reviewed {
        saved,
        capture: draft.review_capture(),
    }
}

#[test]
fn historical_absence_stays_absent_until_explicit_complete_choices() {
    let original = base(None);
    let mut draft = Draft::new(original.clone());
    assert!(!draft.chat_budget.selected);
    assert!(draft.chat_budget.model_attempts.is_empty());
    assert!(draft.chat_budget.tool_calls.is_empty());
    assert!(draft.chat_budget.elapsed_seconds.is_empty());
    assert!(!draft.dirty());
    assert!(draft.request().is_none());
    draft.common.push_str("ordinary context edit");
    draft.edited();
    assert!(draft.request().unwrap().preferences.chat_budget.is_none());
    draft.chat_budget.selected = true;
    draft.edited();
    assert!(draft.request().is_none(), "blank is never a default/zero");
    choose(&mut draft);
    let request = draft.request().unwrap();
    let mut expected = original;
    expected.set_primary_agent_prompt_text(draft.common.clone());
    expected.preferences.chat_budget = Some(limits());
    assert_eq!(
        request, expected,
        "limits cannot alter roles, pins, defaults, sources or consent"
    );
}

#[test]
fn exact_invalid_numbers_never_trim_clamp_or_become_unlimited() {
    for raw in [
        "",
        " ",
        " 1",
        "1 ",
        "+1",
        "-1",
        "1.0",
        "1e3",
        "1\n",
        "1\r\n",
        "１２",
        "日本 e\u{301}",
        "4294967296",
    ] {
        for field in 0..3 {
            let mut draft = Draft::new(base(None));
            choose(&mut draft);
            match field {
                0 => draft.chat_budget.model_attempts = raw.into(),
                1 => draft.chat_budget.tool_calls = raw.into(),
                _ => draft.chat_budget.elapsed_seconds = raw.into(),
            }
            draft.edited();
            assert!(draft.dirty());
            assert!(draft.request().is_none(), "invalid field {field}: {raw:?}");
            let retained = draft.chat_budget.clone();
            let mut saved = draft.base.clone();
            saved.revision += 1;
            saved.preferences.model_rules.all.compaction = Some(CompactionMode::Provider);
            draft.acknowledge(saved, draft.edit, false);
            assert!(draft.chat_budget == retained);
        }
    }
    for field in [0, 2] {
        let mut draft = Draft::new(base(None));
        choose(&mut draft);
        if field == 0 {
            draft.chat_budget.model_attempts = "0".into();
        } else {
            draft.chat_budget.elapsed_seconds = "0".into();
        }
        draft.edited();
        assert!(draft.request().is_none());
    }
    let mut draft = Draft::new(base(None));
    choose(&mut draft);
    draft.chat_budget.model_attempts = u32::MAX.to_string();
    draft.chat_budget.tool_calls = u32::MAX.to_string();
    draft.chat_budget.elapsed_seconds = u32::MAX.to_string();
    draft.edited();
    assert_eq!(
        draft.request().unwrap().preferences.chat_budget,
        Some(OrdinaryChatBudget {
            model_attempts: u32::MAX,
            tool_calls: u32::MAX,
            elapsed_seconds: u32::MAX,
        })
    );
    draft.chat_budget.tool_calls = "0".into();
    draft.edited();
    assert_eq!(
        draft
            .request()
            .unwrap()
            .preferences
            .chat_budget
            .unwrap()
            .tool_calls,
        0
    );
}

#[test]
fn explicit_set_replace_remove_and_discard_use_same_full_document_revision() {
    let mut draft = Draft::new(base(None));
    choose(&mut draft);
    let mut saved = draft.request().unwrap();
    let capture = draft.begin_save();
    saved.revision += 1;
    assert!(capture.matches(&saved, Some(limits())));
    draft.acknowledge(saved.clone(), capture.edit, true);
    assert!(!draft.dirty());
    assert_eq!(draft.base.preferences.chat_budget, Some(limits()));
    draft.chat_budget.model_attempts = "23".into();
    draft.edited();
    let replaced = draft.request().unwrap();
    assert_eq!(replaced.revision, saved.revision);
    assert_eq!(replaced.preferences.chat_budget.unwrap().model_attempts, 23);
    draft.chat_budget.selected = false;
    draft.edited();
    let removed = draft.request().unwrap();
    let mut expected = saved.clone();
    expected.preferences.chat_budget = None;
    assert_eq!(removed, expected);
    assert_eq!(
        draft.chat_budget.model_attempts, "23",
        "presence choice retains mounted text"
    );
    draft.discard();
    assert_eq!(draft.chat_budget.model_attempts, "13");
    assert!(draft.chat_budget.selected);
    draft.chat_budget.selected = false;
    draft.edited();
    let mut removed = draft.request().unwrap();
    let capture = draft.begin_save();
    removed.revision += 1;
    draft.acknowledge(removed, capture.edit, true);
    assert!(!draft.dirty());
    assert!(draft.base.preferences.chat_budget.is_none());
    assert_eq!(
        draft.chat_budget.model_attempts, "13",
        "ACK need not rewrite an inactive input"
    );
    draft.discard();
    assert!(draft.chat_budget.model_attempts.is_empty());
}

#[test]
fn matched_ack_keeps_leading_zero_bytes_and_marks_only_matching_generation_clean() {
    let mut draft = Draft::new(base(None));
    choose(&mut draft);
    draft.chat_budget.model_attempts = "00013".into();
    draft.chat_budget.tool_calls = "000".into();
    draft.chat_budget.elapsed_seconds = "00071".into();
    draft.edited();
    let retained = draft.chat_budget.clone();
    let mut saved = draft.request().unwrap();
    let capture = draft.begin_save();
    saved.revision += 1;
    let before_ack = comparison(&draft, saved.clone());
    draft.acknowledge(saved, capture.edit, true);
    assert!(draft.chat_budget == retained);
    assert!(!draft.dirty());
    assert!(
        !draft.review(&before_ack),
        "late comparison cannot rebase after ACK"
    );
}

#[test]
fn newer_equal_numeric_edit_and_ime_survive_old_full_ack() {
    let mut draft = Draft::new(base(None));
    choose(&mut draft);
    let mut saved = draft.request().unwrap();
    let capture = draft.begin_save();
    draft.chat_budget.model_attempts = "14".into();
    draft.edited();
    draft.chat_budget.model_attempts = "13".into();
    draft.edited(); // user Undo to equal bytes
    saved.revision += 1;
    draft.acknowledge(saved.clone(), capture.edit, true);
    assert_eq!(draft.chat_budget.model_attempts, "13");
    assert!(
        draft.dirty(),
        "equal content after newer edits is not an old ACK"
    );
    assert!(draft.request().is_some());
    let capture = draft.begin_save();
    draft.composing = true;
    draft.chat_budget.model_attempts = "日本 e\u{301}\r\n".into();
    draft.edited();
    let raw = draft.chat_budget.clone();
    saved.revision += 1;
    draft.acknowledge(saved, capture.edit, true);
    assert!(draft.chat_budget == raw);
    assert!(draft.composing);
    assert!(draft.request().is_none());
    draft.discard();
    assert!(draft.chat_budget == raw);
    draft.composing = false;
    draft.discard();
    assert_eq!(draft.chat_budget.model_attempts, "13");
}

#[test]
fn immediate_compaction_ack_keeps_invalid_budget_and_all_other_draft_bits() {
    let mut draft = Draft::new(base(Some(limits())));
    draft.common.push_str("\r\n unsaved\n");
    draft.compaction_percent = "".into();
    draft
        .tail_cadence
        .insert("disabled-profile".into(), "".into());
    draft.retained_tails.insert(
        "inactive-tail".into(),
        TailFile {
            path: "exact/日本.md".into(),
            every_turns: 21,
        },
    );
    draft.chat_budget.model_attempts = "1e".into();
    draft.edited();
    let before = draft.clone();
    let mut saved = draft.base.clone();
    saved.preferences.model_rules.all.compaction = Some(CompactionMode::Provider);
    assert_eq!(
        saved.preferences.chat_budget,
        Some(limits()),
        "switch sends only saved policy"
    );
    let capture = draft.begin_save();
    draft.chat_budget.elapsed_seconds = "".into();
    draft.edited();
    draft.composing = true;
    saved.revision += 1;
    draft.acknowledge(saved, capture.edit, false);
    assert_eq!(draft.chat_budget.model_attempts, "1e");
    assert_eq!(draft.chat_budget.elapsed_seconds, "");
    assert_eq!(draft.common.as_bytes(), before.common.as_bytes());
    assert_eq!(draft.instruction_bundles, before.instruction_bundles);
    assert_eq!(draft.tails, before.tails);
    assert_eq!(draft.retained_tails, before.retained_tails);
    assert_eq!(draft.tail_cadence, before.tail_cadence);
    assert_eq!(draft.compaction_percent, "");
    assert!(draft.composing);
    assert!(draft.request().is_none());
    assert!(!draft.base.preferences.subagents_enabled);
}

#[test]
fn review_rebases_only_untouched_budget_and_preserves_unsaved_raw_choices() {
    let mut draft = Draft::new(base(None));
    let mut saved = draft.base.clone();
    saved.revision += 1;
    saved.preferences.chat_budget = Some(limits());
    saved.set_primary_agent_prompt_text("Updated on another machine".into());
    assert!(draft.review(&comparison(&draft, saved.clone())));
    assert_eq!(draft.common, saved.primary_agent_prompt_text());
    assert!(draft.chat_budget.selected);
    assert_eq!(draft.chat_budget.model_attempts, "13");
    assert!(!draft.dirty());
    draft.chat_budget.elapsed_seconds = " 71\r\n".into();
    draft.edited();
    draft.common.push_str("local e\u{301}\r\n");
    draft.edited();
    let raw = draft.chat_budget.clone();
    let text = draft.common.clone();
    saved.revision += 1;
    saved.preferences.chat_budget = None;
    let reviewed = comparison(&draft, saved.clone());
    assert!(draft.review(&reviewed));
    assert!(draft.chat_budget == raw);
    assert_eq!(draft.common.as_bytes(), text.as_bytes());
    assert!(draft.base.preferences.chat_budget.is_none());
    assert!(draft.request().is_none());
    draft.discard();
    assert!(!draft.chat_budget.selected);
    assert!(draft.chat_budget.elapsed_seconds.is_empty());
    assert_eq!(draft.common, saved.primary_agent_prompt_text());
}

#[test]
fn save_review_discard_generations_reject_aba_and_old_equal_revision_callbacks() {
    let mut draft = Draft::new(base(None));
    choose(&mut draft);
    let review = comparison(&draft, draft.base.clone());
    draft.chat_budget.model_attempts = "14".into();
    draft.edited();
    draft.chat_budget.model_attempts = "13".into();
    draft.edited();
    assert!(
        !draft.review(&review),
        "draft A-B-A cannot apply an old comparison"
    );
    let before_save = comparison(&draft, draft.base.clone());
    let first = draft.begin_save();
    assert!(!draft.review(&before_save));
    draft.rejected(first, false);
    assert!(!draft.pending);
    assert!(draft.dirty());
    let second = draft.begin_save();
    assert!(!draft.save_current(first));
    assert!(draft.save_current(second));
    let same_revision = comparison(&draft, draft.base.clone());
    assert!(draft.review(&same_revision));
    assert!(!draft.pending);
    assert!(draft.dirty());
    assert!(draft.request().is_some());
    assert!(!draft.save_current(second));
    let mut observed = draft.base.clone();
    observed.revision += 1;
    observed.preferences.chat_budget = Some(limits());
    let later = comparison(&draft, observed);
    assert!(draft.review(&later));
    assert!(!draft.pending);
    assert!(!draft.save_current(second));
    let before_discard = comparison(&draft, draft.base.clone());
    draft.discard();
    assert!(!draft.review(&before_discard));
}

#[test]
fn acknowledgement_requires_exact_next_revision_and_policy_presence_values() {
    let mut draft = Draft::new(base(None));
    choose(&mut draft);
    let capture = draft.begin_save();
    let mut saved = draft.base.clone();
    saved.revision += 1;
    assert!(!capture.matches(&saved, Some(limits())));
    saved.preferences.chat_budget = Some(limits());
    assert!(capture.matches(&saved, Some(limits())));
    saved.preferences.chat_budget.as_mut().unwrap().tool_calls = 1;
    assert!(
        !capture.matches(&saved, Some(limits())),
        "cannot accept fabricated tool allowance"
    );
    saved.preferences.chat_budget = Some(limits());
    saved.revision += 1;
    assert!(!capture.matches(&saved, Some(limits())));
    saved.revision -= 1;
    saved.preferences.chat_budget = None;
    assert!(capture.matches(&saved, None));
}

#[test]
fn captured_runtime_principal_and_session_aba_cannot_ack_or_review_budget() {
    use dioxus::prelude::*;
    let mut dom = VirtualDom::new(|| {
        let mut app = use_signal(crate::models::AppState::default);
        use_hook(move || {
            app.write().chat.input = "unsent 日本 e\u{301}\r\n\n".into();
            let binding = kanto_contracts::identity::SessionBinding {
                runtime_id: "a".repeat(32),
                principal_id: "test-actor".into(),
                session_id: "1".repeat(64),
            };
            app.write().auth.binding = Some(binding.clone());
            let source = crate::features::run_view::capture(app);
            let mut draft = Draft::new(base(None));
            choose(&mut draft);
            let capture = draft.begin_save();
            let retained = draft.chat_budget.clone();
            app.write().runtime.selection_epoch = crate::features::draft::Edit::default();
            app.write().runtime.selection_epoch = crate::features::draft::Edit::default();
            assert!(!source.runtime_current());
            assert!(draft.save_current(capture)); // both source AND owner fence are required
            assert!(draft.chat_budget == retained);
            let source = crate::features::run_view::capture(app);
            app.write().auth.selection_epoch = crate::features::draft::Edit::default();
            app.write().auth.selection_epoch = crate::features::draft::Edit::default();
            assert!(!source.runtime_current());
            let source = crate::features::run_view::capture(app);
            let mut other = binding.clone();
            other.session_id = "2".repeat(64);
            app.write().auth.binding = Some(other);
            assert!(!source.runtime_current());
            // Session transitions must issue a fresh selection epoch even when A returns.
            app.write().auth.selection_epoch = crate::features::draft::Edit::default();
            app.write().auth.binding = Some(binding);
            assert!(!source.runtime_current());
            assert_eq!(app.peek().chat.input, "unsent 日本 e\u{301}\r\n\n");
            assert!(draft.chat_budget == retained);
        });
        rsx! {}
    });
    dom.rebuild_in_place();
}
