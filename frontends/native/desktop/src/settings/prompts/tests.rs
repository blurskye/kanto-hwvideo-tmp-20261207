use super::{
    body_placeholder, clamp_lines, delete_message, excerpt, fill_ins, matching, pad_fill_ins,
    users, with_part, CHIP_PAD,
};
use kanto_contracts::prompts::{LibraryPrompt, PromptKind, PromptUse, PromptUseMode, StackOwner};
use kanto_contracts::providers::model_rules::{
    ModelPromptBlock, ModelPromptSource, ModelRule, ModelRules, PromptPart,
};

fn prompt(id: &str, name: &str, body: &str, everyone: &[PromptKind]) -> LibraryPrompt {
    LibraryPrompt {
        id: id.into(),
        name: name.into(),
        kind: PromptKind::System,
        body: body.into(),
        created_at: 0,
        everyone: everyone.to_vec(),
    }
}

fn used(
    owner: StackOwner,
    name: &str,
    prompt_id: &str,
    on: bool,
    mode: PromptUseMode,
) -> PromptUse {
    PromptUse {
        owner,
        owner_name: name.into(),
        prompt_id: prompt_id.into(),
        part: PromptKind::System,
        on,
        mode,
    }
}

fn agent(id: &str) -> StackOwner {
    StackOwner::Agent(id.into())
}

fn bot(id: &str) -> StackOwner {
    StackOwner::Bot(id.into())
}

#[test]
fn a_card_says_who_uses_the_prompt() {
    let review = prompt("r", "Review", "", &[]);
    assert_eq!(users(&review, &[], None), "Not used yet");
    let uses = [
        used(agent("a"), "Coder", "r", true, PromptUseMode::Linked),
        used(bot("b"), "Scout", "r", true, PromptUseMode::Copy),
        used(agent("a"), "Coder", "r", true, PromptUseMode::Linked),
        used(agent("c"), "Writer", "other", true, PromptUseMode::Linked),
    ];
    assert_eq!(users(&review, &uses, None), "Used by Coder, Scout");
    let more = [
        used(agent("a"), "Coder", "r", true, PromptUseMode::Linked),
        used(bot("b"), "Scout", "r", true, PromptUseMode::Copy),
        used(agent("c"), "Writer", "r", true, PromptUseMode::Linked),
        used(agent("d"), "Tester", "r", true, PromptUseMode::Linked),
        used(agent("e"), "Off", "r", false, PromptUseMode::Linked),
    ];
    assert_eq!(users(&review, &more, None), "Used by Coder, Scout +2");
}

#[test]
fn a_prompt_every_agent_gets_names_the_stacks_that_turned_it_off() {
    let kanto = prompt("k", "Kanto system prompt", "", &[PromptKind::System]);
    let on = [used(
        agent("a"),
        "Coder",
        "k",
        true,
        PromptUseMode::Inherited,
    )];
    assert_eq!(users(&kanto, &on, None), "Every agent and bot");
    let off = [
        used(agent("a"), "Coder", "k", false, PromptUseMode::Inherited),
        used(agent("b"), "Writer", "k", false, PromptUseMode::Inherited),
        used(bot("c"), "Scout", "k", false, PromptUseMode::Inherited),
        used(bot("c"), "Scout", "k", false, PromptUseMode::Inherited),
    ];
    assert_eq!(
        users(&kanto, &off, None),
        "Every agent and bot but 2 agents and 1 bot"
    );
    assert_eq!(
        users(&kanto, &off[2..], None),
        "Every agent and bot but 1 bot"
    );
}

#[test]
fn deleting_says_what_goes_and_that_copies_stay() {
    let lonely = prompt("p", "Plain", "", &[]);
    assert_eq!(delete_message(&lonely, &[]), "It is not used anywhere.");
    let shared = prompt("p", "Plain", "", &[PromptKind::Reminder]);
    assert_eq!(
        delete_message(&shared, &[]),
        "Every agent and bot stops getting it. Copies stay as written text."
    );
    let two = [
        used(agent("a"), "Coder", "p", true, PromptUseMode::Linked),
        used(bot("b"), "Scout", "p", false, PromptUseMode::Copy),
        used(agent("x"), "Inherited", "p", true, PromptUseMode::Inherited),
    ];
    assert_eq!(
        delete_message(&lonely, &two),
        "It goes from Coder and Scout. Copies stay as written text."
    );
    let five: Vec<PromptUse> = ["A", "B", "C", "D", "E"]
        .iter()
        .map(|name| used(agent(name), name, "p", true, PromptUseMode::Linked))
        .collect();
    assert_eq!(
        delete_message(&shared, &five),
        "Every agent and bot stops getting it. It goes from A, B, C and 2 more. Copies stay as \
         written text."
    );
    assert_eq!(
        delete_message(&lonely, &five[..3]),
        "It goes from A, B and C. Copies stay as written text."
    );
}

#[test]
fn search_matches_name_or_words_and_lists_by_name() {
    let prompts = [
        prompt("1", "zeta", "Review the diff", &[]),
        prompt("2", "Alpha", "Write tests", &[]),
        prompt("3", "beta", "Plan the work", &[]),
    ];
    let names = |query: &str| -> Vec<String> {
        matching(&prompts, query)
            .into_iter()
            .map(|prompt| prompt.name.clone())
            .collect()
    };
    assert_eq!(names(""), ["Alpha", "beta", "zeta"]);
    assert_eq!(names("  REVIEW "), ["zeta"]);
    assert_eq!(names("alp"), ["Alpha"]);
    assert!(names("nothing").is_empty());
}

#[test]
fn fill_ins_are_listed_once_in_the_order_they_appear() {
    assert_eq!(
        fill_ins("Hi {{user}}, today is {{ Today }}. {{user}} again, {{not a fill}} {{}} {{bot"),
        ["user", "today"]
    );
    assert!(fill_ins("No fill-ins here").is_empty());
}

#[test]
fn a_card_excerpt_drops_markdown_markers_and_marks_strong_words() {
    let (text, strong) = excerpt("# Rules\n\n- **Never** push\n* Ask **first** please\n");
    assert_eq!(text, "Rules\nNever push\nAsk first please");
    let marked: Vec<&str> = strong.iter().map(|range| &text[range.clone()]).collect();
    assert_eq!(marked, ["Never", "first"]);
    let (text, strong) = excerpt("Unclosed **bold stays");
    assert_eq!(text, "Unclosed **bold stays");
    assert!(strong.is_empty());
}

#[test]
fn a_card_excerpt_keeps_whole_lines_and_ends_a_cut_with_an_ellipsis() {
    let chars = |most: usize| move |line: &str| line.chars().count() <= most;
    let text = "Answer short first.\nOffer more.\nNo preamble, no recap of the question.";
    let (shown, kept) = clamp_lines(text, 3, chars(20));
    assert_eq!(shown, "Answer short first.\nOffer more.\nNo preamble, no…");
    assert_eq!(
        &text[..kept],
        "Answer short first.\nOffer more.\nNo preamble, no"
    );
    // A wrap point turns into a line break; the bytes before the cut keep their offsets.
    let (shown, kept) = clamp_lines("one two three four five", 2, chars(9));
    assert_eq!(shown, "one two\nthree…");
    assert_eq!(kept, "one two three".len());
    // Text that fits is left alone.
    assert_eq!(
        clamp_lines("short text", 3, chars(20)),
        ("short text".into(), 10)
    );
    // The ellipsis replaces a trailing comma, and a word goes when the "…" would not fit.
    assert_eq!(clamp_lines("aaaa bbbb, cccc", 1, chars(11)).0, "aaaa bbbb…");
    assert_eq!(clamp_lines("aaaa bbbb, cccc", 1, chars(10)).0, "aaaa…");
}

#[test]
fn every_agent_switches_keep_system_before_reminder() {
    use PromptKind::{Reminder, System};
    assert_eq!(with_part(&[], Reminder, true), [Reminder]);
    assert_eq!(with_part(&[Reminder], System, true), [System, Reminder]);
    assert_eq!(with_part(&[System, Reminder], System, false), [Reminder]);
    assert!(with_part(&[System], System, false).is_empty());
}

#[test]
fn the_canvas_placeholder_names_every_fill_in() {
    assert_eq!(
        body_placeholder(),
        "Write the prompt. {{today}}, {{project}}, {{bot}}, {{agent}}, {{budget}}, {{user}} are \
         filled in when it's sent."
    );
}

#[test]
fn a_card_names_the_model_rules_that_send_the_prompt() {
    let brief = prompt("be-brief", "Be brief", "", &[]);
    let compaction = prompt("kanto-compaction", "Kanto compaction prompt", "", &[]);
    let none = ModelRules::default();
    assert_eq!(users(&brief, &[], Some(&none)), "Not used yet");
    // The shipped summary prompt writes every model's summaries until a rule picks another.
    assert_eq!(users(&compaction, &[], Some(&none)), "Used by Every model");
    let stack = |on| ModelRule {
        prompts: Some(vec![ModelPromptBlock {
            id: "row".into(),
            part: PromptPart::System,
            on,
            source: ModelPromptSource::Prompt {
                prompt_id: "be-brief".into(),
            },
        }]),
        ..ModelRule::default()
    };
    let mut rules = ModelRules {
        all: stack(true),
        ..ModelRules::default()
    };
    assert_eq!(users(&brief, &[], Some(&rules)), "Used by Every model");
    rules.all = stack(false);
    assert_eq!(users(&brief, &[], Some(&rules)), "Not used yet");
    rules.models.insert(
        "gpt-5".into(),
        ModelRule {
            summary_prompt: Some("be-brief".into()),
            ..ModelRule::default()
        },
    );
    assert_eq!(users(&brief, &[], Some(&rules)), "Used by gpt-5");
    assert_eq!(
        users(&compaction, &[], Some(&rules)),
        "Used by All but 1 model"
    );
    let uses = [used(
        agent("a"),
        "Coder",
        "be-brief",
        true,
        PromptUseMode::Linked,
    )];
    assert_eq!(users(&brief, &uses, Some(&rules)), "Used by Coder, gpt-5");
}

#[test]
fn a_fill_in_chip_is_padded_and_bold_words_after_it_move_along() {
    let (text, strong) = pad_fill_ins("In {{project}}, check", vec![16..21]);
    assert_eq!(
        text,
        format!("In {CHIP_PAD}{{{{project}}}}{CHIP_PAD}, check")
    );
    let shift = 2 * CHIP_PAD.len();
    assert_eq!(strong, vec![16 + shift..21 + shift]);
    assert_eq!(&text[strong[0].clone()], "check");
}
