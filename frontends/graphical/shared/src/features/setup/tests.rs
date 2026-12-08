use super::*;

fn model(provider: &str, id: &str) -> ModelChoice {
    ModelChoice {
        provider: provider.to_owned(),
        id: id.to_owned(),
        label: id.to_owned(),
    }
}

fn saved(provider: &str, id: &str) -> DefaultRuntimeSelection {
    DefaultRuntimeSelection {
        model_selection: None,
        agent_id: String::new(),
        provider_id: provider.to_owned(),
        model_id: id.to_owned(),
        thinking_variant: ThinkingVariant::Default,
    }
}

#[test]
fn a_typed_folder_is_named_after_its_last_part() {
    let unix = folder("  /home/a/kanto/ ").unwrap();
    assert_eq!(unix.title, "kanto");
    assert_eq!(unix.path, "/home/a/kanto/");
    assert_eq!(folder(r"C:\Users\a\notes").unwrap().title, "notes");
    assert_eq!(
        folder("/").unwrap().title,
        "/",
        "the root keeps its path as the name"
    );
}

#[test]
fn an_empty_or_overlong_folder_is_not_a_project() {
    assert_eq!(folder(""), None);
    assert_eq!(folder("   "), None);
    assert_eq!(folder(&format!("/{}", "a".repeat(4096))), None);
    let long = folder(&format!("/{}", "b".repeat(300))).unwrap();
    assert_eq!(long.title.len(), 256, "the name is cut to the title limit");
}

#[test]
fn steps_walk_forward_and_back_between_welcome_and_ready() {
    assert_eq!(Step::Welcome.next(), Step::Account);
    assert_eq!(Step::Account.next(), Step::Machine);
    assert_eq!(Step::Projects.next(), Step::Keys);
    assert_eq!(Step::Keys.next(), Step::Model);
    assert_eq!(Step::Model.back(), Step::Keys);
    assert_eq!(Step::Access.next(), Step::Ready);
    assert_eq!(Step::Ready.next(), Step::Ready);
    assert_eq!(Step::Account.back(), Step::Welcome);
    assert_eq!(Step::Machine.back(), Step::Account);
    assert_eq!(Step::Welcome.back(), Step::Welcome);
}

#[test]
fn the_model_is_your_pick_then_the_saved_default_then_the_first() {
    let models = [
        model("claude", "a"),
        model("openai", "b"),
        model("openai", "c"),
    ];
    let pick = ("openai".to_owned(), "c".to_owned());
    assert_eq!(
        chosen(&models, Some(&pick), &saved("openai", "b")),
        Some(model("openai", "c"))
    );
    assert_eq!(
        chosen(&models, None, &saved("openai", "b")),
        Some(model("openai", "b"))
    );
    let gone = ("openai".to_owned(), "gone".to_owned());
    assert_eq!(
        chosen(&models, Some(&gone), &saved("x", "y")),
        Some(model("claude", "a"))
    );
    assert_eq!(chosen(&[], None, &saved("openai", "b")), None);
}

#[test]
fn the_effort_is_your_pick_then_medium_then_the_first() {
    let levels = [
        ThinkingVariant::Low,
        ThinkingVariant::Medium,
        ThinkingVariant::High,
    ];
    assert_eq!(
        effort(&levels, Some(ThinkingVariant::High)),
        Some(ThinkingVariant::High)
    );
    assert_eq!(
        effort(&levels, Some(ThinkingVariant::Max)),
        Some(ThinkingVariant::Medium)
    );
    assert_eq!(effort(&levels, None), Some(ThinkingVariant::Medium));
    let no_medium = [ThinkingVariant::High, ThinkingVariant::Max];
    assert_eq!(effort(&no_medium, None), Some(ThinkingVariant::High));
    assert_eq!(effort(&[], Some(ThinkingVariant::High)), None);
}

#[test]
fn every_access_level_is_offered_once() {
    let scopes: Vec<_> = ACCESS.iter().map(|(scope, ..)| *scope).collect();
    assert_eq!(
        scopes,
        [
            AccessScope::ReadOnly,
            AccessScope::WorkspaceWrite,
            AccessScope::AutoReview,
            AccessScope::FullAccess
        ]
    );
}

#[test]
fn a_suggested_folder_says_git_and_when_it_changed() {
    // Mon 2026-11-30 09:00 UTC.
    let now = 1_796_029_200;
    assert_eq!(
        folder_line(true, Some(now - 3_600), now, 0),
        "Git · changed today"
    );
    assert_eq!(
        folder_line(true, Some(now - 86_400), now, 0),
        "Git · changed yesterday"
    );
    assert_eq!(
        folder_line(false, Some(now - 9 * 86_400), now, 0),
        "Changed last week"
    );
    assert_eq!(
        folder_line(false, Some(now - 30 * 86_400), now, 0),
        "Changed Oct 31"
    );
    assert_eq!(folder_line(true, None, now, 0), "Git");
    assert_eq!(folder_line(false, None, now, 0), "");
}

#[test]
fn a_dropped_folder_is_the_suggestion_with_its_name() {
    let suggested = vec![SuggestedProjectFolder {
        name: "kanto".into(),
        path: "/home/a/code/kanto".into(),
        git: true,
        modified_at: None,
    }];
    assert_eq!(
        dropped(" kanto ", &suggested).map(|folder| folder.path.as_str()),
        Some("/home/a/code/kanto")
    );
    assert!(
        dropped("notes", &suggested).is_none(),
        "an unknown folder's path must be typed"
    );
    assert!(dropped("", &suggested).is_none());
}

#[test]
fn a_tile_owns_accounts_of_its_company_signed_in_its_way() {
    let names: Vec<_> = TILES.iter().map(|tile| tile.name).collect();
    assert_eq!(
        names,
        [
            "Claude Subscription",
            "OpenAI Codex",
            "GitHub Copilot",
            "Gemini CLI Subscription",
            "OpenRouter",
            "Anthropic"
        ]
    );
    let (subscription, anthropic, openrouter) = (TILES[0], TILES[5], TILES[4]);
    assert!(subscription.owns("claude", "claude_code"));
    assert!(
        subscription.owns("claude", "agent_sdk"),
        "any Claude sign-in is the subscription"
    );
    assert!(!subscription.owns("claude", "api_key"));
    assert!(anthropic.owns("claude", "api_key"));
    assert!(openrouter.owns("openrouter", ""), "the default method");
    assert!(!openrouter.owns("claude", "api_key"));
    assert!(TILES
        .iter()
        .filter(|tile| tile.key)
        .all(|tile| tile.line == "Paste an API key"));
}

#[test]
fn models_get_the_mock_lines_and_the_qr_draws_the_ticket() {
    assert_eq!(
        model_line("Claude Opus 5.5"),
        Some("Most capable, for hard work")
    );
    assert_eq!(model_line("gpt-5"), None);
    let (size, path) = qr_path("kanto1-ticket-for-the-phone").unwrap();
    assert!(size >= 21);
    assert!(path.starts_with('M') && path.contains("h1v1h-1z"));
}

#[test]
fn only_ticked_keys_are_saved_by_their_suggested_names() {
    let found = vec![
        SshKeyCandidate {
            path: "/home/a/.ssh/id_ed25519".into(),
            suggested_name: "GITHUB_SSH_KEY".into(),
            encrypted: false,
        },
        SshKeyCandidate {
            path: "/home/a/.ssh/id_rsa".into(),
            suggested_name: "ID_RSA_SSH_KEY".into(),
            encrypted: true,
        },
    ];
    let ticked = vec!["/home/a/.ssh/id_rsa".to_owned(), "/gone".to_owned()];
    assert_eq!(
        key_selection(&found, &ticked),
        vec![SshKeySelection {
            path: "/home/a/.ssh/id_rsa".into(),
            name: "ID_RSA_SSH_KEY".into(),
        }]
    );
    assert!(key_selection(&found, &[]).is_empty());
}
#[test]
fn the_machine_step_names_the_system_and_when_each_device_paired() {
    assert_eq!(os_label("linux").as_deref(), Some("Linux"));
    assert_eq!(os_label("macos").as_deref(), Some("macOS"));
    assert_eq!(os_label("haiku").as_deref(), Some("Haiku"));
    assert_eq!(os_label(" "), None);
    let now = 1_800_000_000;
    assert_eq!(paired_line(now - 5, now), "Paired just now");
    assert_eq!(paired_line(now - 240, now), "Paired 4m ago");
}
