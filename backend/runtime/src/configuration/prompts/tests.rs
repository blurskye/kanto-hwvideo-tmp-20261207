use super::*;

fn prompt(id: &str, everyone: Vec<PromptKind>) -> LibraryPrompt {
    LibraryPrompt {
        id: id.into(),
        name: "Shared wording".into(),
        body: "source".into(),
        kind: PromptKind::System,
        everyone,
        created_at: 10,
    }
}

#[test]
fn assembled_stack_resolves_links_copies_disabled_blocks_and_own_in_order() {
    use PromptKind::{Reminder, System};
    let owner = StackOwner::Agent("coding".into());
    let mut settings = PromptSettings {
        library: vec![prompt("shared", vec![System, Reminder])],
        ..Default::default()
    };
    settings.agents.insert(
        "coding".into(),
        PromptStack {
            remind_every: 3,
            blocks: vec![
                PromptBlock {
                    id: "own".into(),
                    part: System,
                    on: true,
                    content: BlockContent::Own,
                },
                PromptBlock {
                    id: PromptBlock::inherited_id("shared", System),
                    part: System,
                    on: false,
                    content: BlockContent::Inherited {
                        prompt_id: "shared".into(),
                        assigned_part: System,
                    },
                },
                PromptBlock {
                    id: "copy".into(),
                    part: System,
                    on: true,
                    content: BlockContent::Copy {
                        prompt_id: "shared".into(),
                        body: "saved copy".into(),
                        from: None,
                    },
                },
                PromptBlock {
                    id: "link".into(),
                    part: System,
                    on: true,
                    content: BlockContent::Linked {
                        prompt_id: "shared".into(),
                    },
                },
            ],
        },
    );
    settings.library[0].body = "edited source".into();
    let stack = assemble(&settings, &owner, "local").unwrap();
    assert_eq!(stack.system, "local\n\nsaved copy\n\nedited source");
    assert_eq!(stack.reminder, "edited source");
    assert_eq!(stack.reminder_prompt_names, ["Shared wording"]);
    assert_eq!(stack.remind_every, 3);
}

#[test]
fn inherited_blocks_default_in_both_parts_and_keep_per_owner_placement_and_switch() {
    use PromptKind::{Reminder, System};
    let owner = StackOwner::Agent("changed".into());
    let mut settings = PromptSettings {
        library: vec![prompt("both", vec![System, Reminder])],
        ..Default::default()
    };
    let mut stack = effective_stack(&settings, &owner);
    let system_id = PromptBlock::inherited_id("both", System);
    let reminder_id = PromptBlock::inherited_id("both", Reminder);
    assert_eq!(stack.remind_every, 0);
    assert_eq!(
        stack
            .blocks
            .iter()
            .map(|b| b.id.as_str())
            .collect::<Vec<_>>(),
        [system_id.as_str(), "own", reminder_id.as_str()]
    );
    stack.blocks[0].on = false;
    reorder(
        &mut stack,
        &ReorderStack {
            expected_revision: 1,
            owner: owner.clone(),
            block_id: system_id.clone(),
            part: Reminder,
            index: usize::MAX,
        },
    )
    .unwrap();
    stack.remind_every = 4;
    settings.agents.insert("changed".into(), stack.clone());
    assert!(valid(&settings));
    assert_eq!(effective_stack(&settings, &owner), stack);
    assert_eq!(
        stack.blocks.last().map(|b| (b.id.as_str(), b.on)),
        Some((system_id.as_str(), false))
    );
    let other = effective_stack(&settings, &StackOwner::Bot("other".into()));
    assert_eq!(other.remind_every, 0);
    assert!(other.blocks.iter().all(|b| b.on));

    save_entry(
        &mut settings,
        SavePrompt {
            expected_revision: 1,
            id: "both".into(),
            name: "Renamed".into(),
            kind: System,
            body: "Updated".into(),
            everyone: vec![Reminder],
        },
        20,
    );
    let updated = effective_stack(&settings, &owner);
    assert_eq!(
        updated
            .blocks
            .iter()
            .map(|b| b.id.as_str())
            .collect::<Vec<_>>(),
        ["own", reminder_id.as_str()]
    );
    assert_eq!(settings.library[0].created_at, 10);
}

#[test]
fn delete_removes_linked_uses_and_detaches_copies_without_changing_their_bytes() {
    let mut state = PromptSettings {
        library: vec![prompt("p", vec![PromptKind::System])],
        ..Default::default()
    };
    let owner = StackOwner::Bot("bot".into());
    let mut stack = effective_stack(&state, &owner);
    stack.remind_every = 6;
    stack.blocks.extend([
        PromptBlock {
            id: "link".into(),
            on: true,
            part: PromptKind::System,
            content: BlockContent::Linked {
                prompt_id: "p".into(),
            },
        },
        PromptBlock {
            id: "copy".into(),
            on: false,
            part: PromptKind::Reminder,
            content: BlockContent::Copy {
                prompt_id: "p".into(),
                body: "  日本\r\n".into(),
                from: Some("Another bot".into()),
            },
        },
    ]);
    state.bots.insert("bot".into(), stack);
    assert!(valid(&state));
    remove_entry(&mut state, "p").unwrap();
    assert!(valid(&state));
    assert!(state.library.is_empty());
    let stack = effective_stack(&state, &owner);
    assert_eq!(stack.remind_every, 6);
    assert_eq!(stack.blocks.len(), 2);
    assert_eq!(
        stack.blocks[1],
        PromptBlock {
            id: "copy".into(),
            on: false,
            part: PromptKind::Reminder,
            content: BlockContent::Text {
                name: "Shared wording".into(),
                body: "  日本\r\n".into(),
                from: Some("Another bot".into())
            },
        }
    );
}

#[test]
fn stacks_reject_unknown_links_duplicate_ids_and_zero_cadence() {
    let state = PromptSettings {
        library: vec![prompt("p", vec![])],
        ..Default::default()
    };
    let block = PromptBlock {
        id: "block".into(),
        on: true,
        part: PromptKind::System,
        content: BlockContent::Linked {
            prompt_id: "not-saved".into(),
        },
    };
    assert!(!valid_stack(
        &state,
        &PromptStack {
            blocks: vec![block],
            remind_every: 1
        }
    ));
    let mut stack = effective_stack(&state, &StackOwner::Agent("a".into()));
    stack.remind_every = 0;
    assert!(valid_stack(&state, &stack));
    stack.remind_every = 1001;
    assert!(!valid_stack(&state, &stack));
    stack.remind_every = 1;
    stack.blocks.push(stack.blocks[0].clone());
    assert!(!valid_stack(&state, &stack));
}
