use super::*;

fn prompt(id: &str, name: &str, body: &str, everyone: Vec<PromptKind>) -> LibraryPrompt {
    LibraryPrompt {
        id: id.into(),
        name: name.into(),
        kind: PromptKind::System,
        body: body.into(),
        created_at: 0,
        everyone,
    }
}

fn used(prompt: &str, owner: StackOwner, name: &str, on: bool, mode: PromptUseMode) -> PromptUse {
    PromptUse {
        owner,
        owner_name: name.into(),
        prompt_id: prompt.into(),
        part: PromptKind::System,
        on,
        mode,
    }
}

#[test]
fn fill_ins_are_listed_once_in_order() {
    assert_eq!(
        fill_ins("On {{today}} for {{ Project }}, {{today}} again, {{not a name}} {{user}"),
        ["today", "project"]
    );
    assert!(fill_ins("no fill-ins").is_empty());
    let placeholder = fill_ins_placeholder();
    for name in FILL_INS {
        assert!(placeholder.contains(&format!("{{{{{name}}}}}")), "{name}");
    }
}

#[test]
fn users_says_who_gets_a_prompt() {
    let everyone = prompt("a", "A", "", vec![PromptKind::System]);
    assert_eq!(users(&everyone, &[]), "Every agent and bot");
    let off = [
        used(
            "a",
            StackOwner::Agent("x".into()),
            "X",
            false,
            PromptUseMode::Inherited,
        ),
        used(
            "a",
            StackOwner::Agent("y".into()),
            "Y",
            false,
            PromptUseMode::Inherited,
        ),
        used(
            "a",
            StackOwner::Bot("z".into()),
            "Z",
            false,
            PromptUseMode::Inherited,
        ),
        used(
            "a",
            StackOwner::Bot("w".into()),
            "W",
            true,
            PromptUseMode::Inherited,
        ),
    ];
    assert_eq!(
        users(&everyone, &off),
        "Every agent and bot but 2 agents and 1 bot"
    );

    let own = prompt("b", "B", "", Vec::new());
    assert_eq!(users(&own, &[]), "Not used yet");
    let linked = [
        used(
            "b",
            StackOwner::Agent("x".into()),
            "Coder",
            true,
            PromptUseMode::Linked,
        ),
        used(
            "b",
            StackOwner::Bot("y".into()),
            "Scout",
            true,
            PromptUseMode::Copy,
        ),
        used(
            "b",
            StackOwner::Bot("z".into()),
            "Muted",
            false,
            PromptUseMode::Linked,
        ),
        used(
            "b",
            StackOwner::Agent("v".into()),
            "Writer",
            true,
            PromptUseMode::Linked,
        ),
        used(
            "other",
            StackOwner::Agent("o".into()),
            "Other",
            true,
            PromptUseMode::Linked,
        ),
    ];
    assert_eq!(users(&own, &linked[..1]), "Used by Coder");
    assert_eq!(users(&own, &linked), "Used by Coder, Scout +1");
}

#[test]
fn delete_description_names_who_loses_it() {
    let own = prompt("b", "B", "", Vec::new());
    assert_eq!(delete_description(&own, &[]), "It is not used anywhere.");
    let uses = [
        used(
            "b",
            StackOwner::Agent("x".into()),
            "Coder",
            true,
            PromptUseMode::Linked,
        ),
        used(
            "b",
            StackOwner::Bot("y".into()),
            "Scout",
            false,
            PromptUseMode::Copy,
        ),
    ];
    assert_eq!(
        delete_description(&own, &uses),
        "It goes from Coder and Scout. Copies stay as written text."
    );
    let everyone = prompt("b", "B", "", vec![PromptKind::Reminder]);
    assert_eq!(
        delete_description(&everyone, &uses[..1]),
        "Every agent and bot stops getting it. It goes from Coder. Copies stay as written text."
    );
    let many: Vec<_> = ["A", "B", "C", "D", "E"]
        .iter()
        .map(|n| {
            used(
                "b",
                StackOwner::Agent((*n).into()),
                n,
                true,
                PromptUseMode::Linked,
            )
        })
        .collect();
    assert!(delete_description(&own, &many).starts_with("It goes from A, B, C and 2 more."));
}

#[test]
fn a_save_replaces_only_its_prompt_and_its_uses() {
    let mut library = Library {
        view: Some(LibraryView {
            revision: 4,
            prompts: vec![
                prompt("a", "A", "", Vec::new()),
                prompt("b", "B", "", Vec::new()),
            ],
            uses: vec![
                used(
                    "a",
                    StackOwner::Agent("x".into()),
                    "X",
                    true,
                    PromptUseMode::Linked,
                ),
                used(
                    "b",
                    StackOwner::Agent("x".into()),
                    "X",
                    true,
                    PromptUseMode::Linked,
                ),
            ],
        }),
        failed: false,
    };
    library.merge_saved(LibraryView {
        revision: 5,
        prompts: vec![prompt("a", "Renamed", "words", vec![PromptKind::System])],
        uses: Vec::new(),
    });
    let view = library.view.as_ref().unwrap();
    assert_eq!(view.revision, 5);
    assert_eq!(library.prompt("a").unwrap().name, "Renamed");
    assert_eq!(library.prompt("b").unwrap().name, "B");
    assert_eq!(view.uses.len(), 1);
    assert_eq!(view.uses[0].prompt_id, "b");

    library.merge_saved(LibraryView {
        revision: 3,
        prompts: vec![prompt("c", "C", "", Vec::new())],
        uses: Vec::new(),
    });
    let view = library.view.as_ref().unwrap();
    assert_eq!(
        view.revision, 5,
        "an older answer never moves the revision back"
    );
    assert_eq!(view.prompts.len(), 3);
}

#[test]
fn everyone_parts_keep_the_stack_order() {
    use PromptKind::{Reminder, System};
    assert_eq!(set_everyone(&[], Reminder, true), [Reminder]);
    assert_eq!(set_everyone(&[Reminder], System, true), [System, Reminder]);
    assert_eq!(set_everyone(&[System, Reminder], System, false), [Reminder]);
    assert!(set_everyone(&[System], System, false).is_empty());
}

fn render_page(id: Option<&'static str>, compact: bool) -> String {
    fn scene(props: (Option<&'static str>, bool)) -> Element {
        let app = use_signal(AppState::default);
        use_context_provider(crate::platform::clipboard::Clipboard::default);
        let library = use_signal(|| Library {
            view: Some(LibraryView {
                revision: 1,
                prompts: vec![prompt(
                    "brief",
                    "Be brief",
                    "Answer in short plain words on {{today}}.",
                    vec![PromptKind::Reminder],
                )],
                uses: Vec::new(),
            }),
            failed: false,
        });
        rsx! {
            PromptPage { app, library, id: props.0.map(str::to_owned), compact: props.1,
                on_close: |_| {}, on_open: |_: String| {} }
        }
    }
    let mut dom = VirtualDom::new_with_props(scene, (id, compact));
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}

#[test]
fn a_prompt_page_has_its_name_every_agent_switches_and_the_canvas() {
    for compact in [false, true] {
        let html = render_page(Some("brief"), compact);
        assert!(html.contains("value=\"Be brief\""), "{html}");
        assert!(html.contains("Every agent and bot gets it in the system prompt"));
        assert!(html.contains("Every agent and bot gets it in the reminder prompt"));
        assert!(html.contains("class=\"pd-canvas\"") && html.contains("on {{today}}."));
        assert!(html.contains("Copy prompt"));
        // An existing prompt saves as you go: no Add button.
        assert!(!html.contains("Add prompt"));
    }
}

#[test]
fn a_new_prompt_has_cancel_on_the_wide_layout_and_add_on_both() {
    let wide = render_page(None, false);
    assert!(wide.contains("Name your prompt") && wide.contains("Add prompt"));
    assert!(wide.contains(">Cancel<"));
    assert!(!wide.contains("Copy prompt"), "nothing to copy yet");
    let phone = render_page(None, true);
    assert!(phone.contains("Add prompt") && !phone.contains(">Cancel<"));
    assert!(phone.contains("aria-label=\"Back\""));
}

#[test]
fn a_prompt_deleted_elsewhere_says_so() {
    let html = render_page(Some("gone"), false);
    assert!(html.contains("This prompt no longer exists."));
}
