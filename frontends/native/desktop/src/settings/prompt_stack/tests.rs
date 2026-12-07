use super::*;
use PromptKind::{Reminder, System};

fn prompt(id: &str, name: &str, body: &str) -> LibraryPrompt {
    LibraryPrompt {
        id: id.into(),
        name: name.into(),
        kind: PromptKind::System,
        body: body.into(),
        created_at: 0,
        everyone: Vec::new(),
    }
}

fn block(id: &str, part: PromptKind, content: BlockContent) -> PromptBlock {
    PromptBlock {
        id: id.into(),
        part,
        on: true,
        content,
    }
}

fn text(id: &str, part: PromptKind) -> PromptBlock {
    let content = BlockContent::Text {
        name: id.into(),
        body: String::new(),
        from: None,
    };
    block(id, part, content)
}

fn stack(blocks: Vec<PromptBlock>) -> PromptStack {
    PromptStack {
        blocks,
        remind_every: 1,
    }
}

fn ids(stack: &PromptStack) -> Vec<(&str, PromptKind)> {
    stack
        .blocks
        .iter()
        .map(|block| (block.id.as_str(), block.part))
        .collect()
}

#[test]
fn a_new_block_goes_last_in_its_part() {
    let start = stack(vec![text("a", System), text("r", Reminder)]);
    let system = appended(start.clone(), text("n", System));
    assert_eq!(
        ids(&system),
        [("a", System), ("n", System), ("r", Reminder)]
    );
    let reminder = appended(start, text("n", Reminder));
    assert_eq!(
        ids(&reminder),
        [("a", System), ("r", Reminder), ("n", Reminder)]
    );
}

#[test]
fn a_dropped_block_takes_the_place_of_the_block_it_lands_on() {
    let start = stack(vec![
        text("a", System),
        text("b", System),
        text("c", System),
        text("r", Reminder),
    ]);
    let down = moved(start.clone(), "a", System, 2);
    assert_eq!(
        ids(&down),
        [("b", System), ("c", System), ("a", System), ("r", Reminder)]
    );
    let up = moved(start.clone(), "c", System, 0);
    assert_eq!(
        ids(&up),
        [("c", System), ("a", System), ("b", System), ("r", Reminder)]
    );
    let across = moved(start.clone(), "b", Reminder, 0);
    assert_eq!(
        ids(&across),
        [
            ("a", System),
            ("c", System),
            ("b", Reminder),
            ("r", Reminder)
        ]
    );
    let past_the_end = moved(start, "r", System, 99);
    assert_eq!(
        ids(&past_the_end),
        [("a", System), ("b", System), ("c", System), ("r", System)]
    );
}

#[test]
fn typing_renames_written_blocks_and_rewrites_copies_only() {
    let copy = BlockContent::Copy {
        prompt_id: "p".into(),
        body: "old".into(),
        from: None,
    };
    let start = stack(vec![
        text("t", System),
        block("c", System, copy),
        block(
            "l",
            System,
            BlockContent::Linked {
                prompt_id: "p".into(),
            },
        ),
    ]);
    let typed = with_typed(start.clone(), |id| match id {
        "t" => Some(("  ".into(), "words".into())),
        "c" => Some(("ignored".into(), "new".into())),
        _ => Some(("x".into(), "x".into())),
    });
    assert_eq!(
        typed.blocks[0].content,
        BlockContent::Text {
            name: "Untitled".into(),
            body: "words".into(),
            from: None,
        }
    );
    assert_eq!(
        typed.blocks[1].content,
        BlockContent::Copy {
            prompt_id: "p".into(),
            body: "new".into(),
            from: None,
        }
    );
    assert_eq!(typed.blocks[2], start.blocks[2]);
}

#[test]
fn the_palette_lists_prompts_by_name_marks_added_ones_and_skips_everyones() {
    let mut everyone = prompt("e", "Everyone", "All of them");
    everyone.everyone = vec![System];
    let prompts = [
        prompt("z", "zeta", "**Last** one\nmore"),
        prompt("a", "Alpha", "\n\nFirst words"),
        everyone,
    ];
    let start = stack(vec![block(
        "l",
        System,
        BlockContent::Linked {
            prompt_id: "z".into(),
        },
    )]);
    let items = library_items(&prompts, &start);
    let names: Vec<(&str, &str, bool)> = items
        .iter()
        .map(|item| (item.name.as_str(), item.hint.as_str(), item.added))
        .collect();
    assert_eq!(
        names,
        [("Alpha", "First words", false), ("zeta", "Last one", true)]
    );
}

#[test]
fn the_reminder_says_turn_or_turns() {
    assert_eq!(remind_label(1), "turn");
    assert_eq!(remind_label(3), "3 turns");
}

#[test]
fn block_titles_and_lines_follow_what_the_block_is() {
    let library = [prompt("p", "Tone", "Be brief.\nAlways.")];
    let view =
        |content: BlockContent| block_view(&block("b", System, content), &library, "Ada", "");
    assert_eq!(
        view(BlockContent::Own),
        ("Ada".into(), "Not written yet".into())
    );
    assert_eq!(
        block_view(
            &block("own", System, BlockContent::Own),
            &library,
            "Ada",
            "Plans trips."
        ),
        ("Ada".into(), "Plans trips.".into())
    );
    let written = BlockContent::Text {
        name: String::new(),
        body: String::new(),
        from: None,
    };
    assert_eq!(view(written), ("Untitled".into(), "Written here".into()));
    let copied = BlockContent::Text {
        name: "Steps".into(),
        body: "One, two".into(),
        from: Some("Bo".into()),
    };
    assert_eq!(
        view(copied),
        ("Steps".into(), "One, two · copied from Bo".into())
    );
    let linked = BlockContent::Linked {
        prompt_id: "p".into(),
    };
    assert_eq!(view(linked), ("Tone".into(), "Be brief.".into()));
    let removed = BlockContent::Linked {
        prompt_id: "gone".into(),
    };
    assert_eq!(view(removed), ("Removed prompt".into(), String::new()));
    let edited = BlockContent::Copy {
        prompt_id: "p".into(),
        body: "Be kind.".into(),
        from: None,
    };
    assert_eq!(
        view(edited),
        ("Tone".into(), "Be kind. · edited for Ada".into())
    );
    let inherited = BlockContent::Inherited {
        prompt_id: "p".into(),
        assigned_part: System,
    };
    assert_eq!(view(inherited), ("Tone".into(), "Be brief.".into()));
}

#[test]
fn a_copy_keeps_library_links_and_says_where_written_words_came_from() {
    let linked = block(
        "a",
        Reminder,
        BlockContent::Linked {
            prompt_id: "p".into(),
        },
    );
    let copy = copied_block(&linked, "Tone", "", "Reviewer", "new".into()).unwrap();
    assert_eq!(
        (copy.id.as_str(), copy.part, copy.on),
        ("new", Reminder, true)
    );
    assert_eq!(copy.content, linked.content);
    let own = block("own", System, BlockContent::Own);
    let copy = copied_block(&own, "Reviewer", "Read carefully", "Reviewer", "b".into()).unwrap();
    assert_eq!(
        copy.content,
        BlockContent::Text {
            name: "Reviewer".into(),
            body: "Read carefully".into(),
            from: Some("Reviewer".into()),
        }
    );
    let inherited = block(
        "i",
        System,
        BlockContent::Inherited {
            prompt_id: "p".into(),
            assigned_part: System,
        },
    );
    assert!(copied_block(&inherited, "Tone", "", "Reviewer", "c".into()).is_none());
}

#[test]
fn copy_targets_list_agents_then_bots_by_name_and_only_bots_have_faces() {
    let agent = |id: &str, name: &str| -> kanto_contracts::configuration::StoredAgent {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": name, "is_main_agent": true,
            "description":"", "icon":"", "provider":"", "model":"", "default_thinking_variant":"", "prompt":""
        }))
        .unwrap()
    };
    let bot: kanto_contracts::bots::Bot = serde_json::from_value(serde_json::json!({
        "id":"bot", "revision":1, "created_at":1, "name":"Archie", "icon":"", "agent_id":"coding",
        "instructions":"", "provider":"", "model":"", "thinking_variant":""
    }))
    .unwrap();
    let targets = copy_targets(vec![agent("w", "writer"), agent("c", "Coding")], vec![bot]);
    let names: Vec<_> = targets
        .iter()
        .map(|target| (target.name.as_str(), target.look.is_some()))
        .collect();
    assert_eq!(
        names,
        [("Coding", false), ("writer", false), ("Archie", true)]
    );
    assert_eq!(targets[2].owner, StackOwner::Bot("bot".into()));
}

#[test]
fn memory_md_reads_like_the_mock() {
    assert_eq!(memory_meta(None, false), "Global, sent every session");
    assert_eq!(
        memory_meta(Some("Scout"), true),
        "Global, then Scout's, sent every session, plus a memory brief with each message"
    );
}

#[test]
fn memory_md_follows_the_bot_switch_before_a_save() {
    let bot = StackOwner::Bot("scout".into());
    let agent = StackOwner::Agent("main".into());
    let daemon = MemoryFileBlock {
        name: "memory.md".into(),
    };
    let off = MemoryLayers {
        file: false,
        agent: true,
    };
    assert_eq!(memory_file_name(&bot, Some(off), Some(&daemon)), None);
    assert_eq!(
        memory_file_name(&bot, Some(MemoryLayers::BOTH), None).as_deref(),
        Some("memory.md")
    );
    assert_eq!(memory_file_name(&bot, None, None), None);
    // An agent's block is the daemon's, whatever was read from Settings › Memory.
    assert_eq!(
        memory_file_name(&agent, Some(off), Some(&daemon)).as_deref(),
        Some("memory.md")
    );
    assert_eq!(
        memory_file_name(&agent, Some(MemoryLayers::BOTH), None),
        None
    );
}

#[test]
fn memory_md_shows_the_global_file_then_a_saved_bots_own() {
    assert_eq!(memory_scopes(&StackOwner::Agent("main".into())), ["you"]);
    assert_eq!(
        memory_scopes(&StackOwner::Bot("scout".into())),
        ["you", "bot:scout"]
    );
    // A new bot has no file of its own yet.
    assert_eq!(memory_scopes(&StackOwner::Bot(String::new())), ["you"]);
    assert_eq!(
        joined(&["# Global\n".into(), "  ".into(), "# Scout".into()]),
        "# Global\n\n# Scout"
    );
}

#[test]
fn a_new_bots_full_prompt_is_asked_for_from_its_draft() {
    let written = |id: &str, body: &str, on: bool| PromptBlock {
        on,
        ..block(
            id,
            Reminder,
            BlockContent::Text {
                name: id.into(),
                body: body.into(),
                from: None,
            },
        )
    };
    let draft = PromptStack {
        blocks: vec![
            block(
                "inherited:rules:system",
                System,
                BlockContent::Inherited {
                    prompt_id: "rules".into(),
                    assigned_part: System,
                },
            ),
            block("own", System, BlockContent::Own),
            written("check", " Review the diff. ", true),
            written("off", "Not sent", false),
            block(
                "linked",
                Reminder,
                BlockContent::Linked {
                    prompt_id: "tests".into(),
                },
            ),
        ],
        remind_every: 3,
    };
    let library = [prompt("tests", "Tests", "Run the tests.")];
    let request = draft_prompt(&draft, "Own words", &library, MemoryLayers::BOTH);
    assert_eq!(request.agent_id, None);
    assert_eq!(request.instructions, "Own words");
    // The prompts every agent and bot gets are the server's to add.
    assert_eq!(request.reminder, "Review the diff.\n\nRun the tests.");
    assert_eq!(request.remind_every, 3);
    assert_eq!(request.memory, MemoryLayers::BOTH);

    let own_off = PromptStack {
        blocks: vec![PromptBlock {
            on: false,
            ..block("own", System, BlockContent::Own)
        }],
        remind_every: 0,
    };
    assert!(draft_prompt(&own_off, "Own words", &[], MemoryLayers::BOTH)
        .instructions
        .is_empty());
}
