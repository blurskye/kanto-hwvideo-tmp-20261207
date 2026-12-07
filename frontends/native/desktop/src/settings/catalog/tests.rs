use super::{hits, Page, GROUPS, ROWS};
use std::collections::HashSet;

#[test]
fn rail_has_twenty_four_pages_and_all_destinations_have_unique_slugs() {
    let labels: Vec<_> = GROUPS.iter().map(|group| group.label).collect();
    assert_eq!(labels, ["App", "AI", "Tools", "Machine", "Data & updates"]);
    let mut slugs = HashSet::new();
    for page in Page::all() {
        assert!(slugs.insert(page.slug()), "duplicate destination: {page:?}");
        assert_eq!(Page::from_slug(page.slug()), Some(page));
        assert!(!page.icon().is_empty());
    }
    assert_eq!(
        GROUPS.iter().map(|group| group.pages.len()).sum::<usize>(),
        24
    );
    assert_eq!(slugs.len(), 24);
    assert!(!GROUPS[4].labelled());
    assert!(GROUPS.iter().take(4).all(|group| group.labelled()));
}

#[test]
fn app_pages_use_this_device_and_the_rest_follow_the_machine() {
    let app: Vec<_> = GROUPS[0].pages.iter().map(|entry| entry.page).collect();
    assert_eq!(
        app,
        [
            Page::General,
            Page::Chat,
            Page::Appearance,
            Page::Notifications,
            Page::Shortcuts
        ]
    );
    for page in Page::all() {
        assert_eq!(page.machine(), !app.contains(&page), "{page:?}");
    }
}

#[test]
fn search_finds_pages_by_their_words_and_setting_titles() {
    assert!(Page::General.matches("startup"));
    assert!(Page::General.matches("your name"));
    assert!(Page::Chat.matches("send"));
    assert!(Page::Appearance.matches("typography"));
    assert!(Page::Appearance.matches("motion"));
    assert!(Page::Providers.matches("oauth"));
    assert!(Page::Chat.matches("thinking"));
    assert_eq!(hits("lean codemode"), [Page::Models]);
    assert!(hits("temperature").is_empty());
    assert!(!Page::Appearance.matches("oauth"));
    assert!(Page::Agents.matches(""));
    let found = hits("reduce motion");
    assert_eq!(found, [Page::Appearance]);
    assert!(hits("  ").is_empty());
    assert!(ROWS.iter().all(|row| !row.title.is_empty()));
}

#[test]
fn network_and_model_overrides_live_on_machines_and_models() {
    assert!(hits("proxies").is_empty());
    assert_eq!(Page::from_slug("network"), None);
    assert_eq!(Page::from_slug("model-overrides"), None);
    assert_eq!(Page::Memory.title(), "Memory");
    assert!(hits("global skills").is_empty());
}

#[test]
fn unfinished_pages_and_sound_are_not_searchable() {
    assert_eq!(Page::from_slug("browser"), Some(Page::Browser));
    assert!(hits("Agent profile").contains(&Page::Browser));
    assert!(hits("Sound when a chat ends").is_empty());
    assert!(!ROWS.iter().any(|row| matches!(
        row.title,
        "Agent access" | "Copies made as" | "Project copies"
    )));
}

#[test]
fn projects_sit_in_machine_between_machines_and_secrets() {
    assert_eq!(Page::from_slug("projects"), Some(Page::Projects));
    let machine: Vec<_> = GROUPS[3].pages.iter().map(|entry| entry.page).collect();
    assert_eq!(machine, [Page::Machines, Page::Projects, Page::Secrets]);
    assert!(hits("folder path").contains(&Page::Projects));
}

#[test]
fn connectors_sit_in_tools_after_skills() {
    let found = hits("Telegram");
    assert_eq!(found, [Page::Connectors]);
    assert_eq!(Page::from_slug("connectors"), Some(Page::Connectors));
    let tools: Vec<_> = GROUPS[2].pages.iter().map(|entry| entry.page).collect();
    assert_eq!(
        tools,
        [
            Page::Tools,
            Page::Extensions,
            Page::Skills,
            Page::Connectors,
            Page::Hooks,
            Page::EditorTerminal,
            Page::Browser
        ]
    );
}
