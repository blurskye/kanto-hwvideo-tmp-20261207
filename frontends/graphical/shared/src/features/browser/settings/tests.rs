use super::*;

fn profile(id: &str, name: &str) -> SavedBrowserProfile {
    SavedBrowserProfile {
        folder_path: None,
        id: id.into(),
        name: name.into(),
        agent_grant: kanto_contracts::browser::BrowserGrant::None,
    }
}

fn roster() -> BrowserProfiles {
    BrowserProfiles {
        revision: 1,
        profiles: vec![
            profile("sandbox", "sandbox"),
            profile("p-notes", "reading notes"),
        ],
        default_profile: "sandbox".into(),
        agent_profile: None,
    }
}

#[test]
fn every_profile_operation_is_pending_until_receipt_and_keeps_saved_values_on_failure() {
    let baseline = roster();
    let cases = [
        (
            Change::Roster(BrowserProfileChange::Create {
                name: "writing".into(),
            }),
            "Couldn't add profile",
        ),
        (
            Change::Roster(BrowserProfileChange::SetDefault {
                id: "p-notes".into(),
            }),
            "Couldn't change default profile",
        ),
        (
            Change::Roster(BrowserProfileChange::SetAgent {
                id: Some("p-notes".into()),
            }),
            "Couldn't change agent profile",
        ),
        (
            Change::Grant("p-notes".into(), BrowserGrant::ReadOnly),
            "Couldn't change agent access",
        ),
    ];
    for (change, failure) in cases {
        let mut model = Model {
            roster: Some(baseline.clone()),
            grants: BTreeMap::from([("p-notes".into(), BrowserGrant::None)]),
            ..Model::default()
        };
        assert_eq!(model.begin(change.clone()), Some(1));
        assert_eq!(model.begin(change.clone()), None);
        assert_eq!(model.roster.as_ref(), Some(&baseline));
        model.finish(None);
        assert_eq!(model.error, Some(failure));
        assert!(model.pending.is_none());
        assert_eq!(model.roster.as_ref(), Some(&baseline));
        assert_eq!(model.grants["p-notes"], BrowserGrant::None);

        if matches!(change, Change::Roster(_)) {
            assert_eq!(
                model.begin(change.clone()),
                None,
                "wait for a current roster"
            );
            model.refresh_roster = false;
        }
        assert_eq!(model.begin(change.clone()), Some(1));
        let mut saved = baseline.clone();
        saved.revision = 2;
        let receipt = match change {
            Change::Roster(BrowserProfileChange::Create { name }) => {
                saved.profiles.push(profile("p-writing", &name));
                Saved::Roster(saved.clone())
            }
            Change::Roster(BrowserProfileChange::SetDefault { id }) => {
                saved.default_profile = id;
                Saved::Roster(saved.clone())
            }
            Change::Roster(BrowserProfileChange::SetAgent { id }) => {
                saved.agent_profile = id;
                Saved::Roster(saved.clone())
            }
            Change::Grant(id, grant) => Saved::Grant(id, grant),
            _ => unreachable!(),
        };
        sort_profiles(&mut saved);
        let is_grant = matches!(&receipt, Saved::Grant(..));
        model.finish(Some(receipt));
        assert!(model.pending.is_none() && model.error.is_none());
        assert_eq!(
            model.roster.as_ref(),
            Some(if is_grant { &baseline } else { &saved })
        );
        assert_eq!(
            model.grants["p-notes"],
            if is_grant {
                BrowserGrant::ReadOnly
            } else {
                BrowserGrant::None
            }
        );
    }
}

#[test]
fn settings_use_the_saved_names_and_disable_both_layouts_during_a_change() {
    fn desktop() -> Element {
        let model =
            use_signal(|| fixture(Some(Change::Grant("p-notes".into(), BrowserGrant::Full))));
        let app = use_signal(AppState::default);
        rsx! { BrowserView { app, model, change: |_| {}, current: true, compact: false } }
    }
    fn phone() -> Element {
        let model = use_signal(|| {
            fixture(Some(Change::Roster(BrowserProfileChange::SetAgent {
                id: None,
            })))
        });
        let app = use_signal(AppState::default);
        rsx! { BrowserView { app, model, change: |_| {}, current: true, compact: true } }
    }
    fn fixture(pending: Option<Change>) -> Model {
        let mut roster = roster();
        roster.agent_profile = Some("p-notes".into());
        Model {
            roster: Some(roster),
            pending,
            ..Default::default()
        }
    }
    for scene in [desktop as fn() -> Element, phone] {
        let mut dom = VirtualDom::new(scene);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        for text in [
            "Sandbox",
            "Reading notes",
            "Add profile",
            "Agent profile",
            "disabled",
        ] {
            assert!(html.contains(text), "missing {text}: {html}");
        }
        assert!(!html.contains("Personal") && !html.contains("Password"));
    }
}

#[test]
fn roster_display_order_does_not_depend_on_generated_ids_or_default() {
    let mut roster = roster();
    roster.profiles.push(profile("p-00", "Writing"));
    roster.default_profile = "p-00".into();
    sort_profiles(&mut roster);
    let options = agent_options(&roster);
    assert_eq!(
        options
            .iter()
            .map(|option| option.label.as_str())
            .collect::<Vec<_>>(),
        [
            "Sandbox (signed out)",
            "Reading notes",
            "Sandbox",
            "Writing"
        ],
    );
}

#[test]
fn name_formatting_does_not_change_identity_or_overwrite_spelling() {
    assert_eq!(profile_name("pErsonal"), "PErsonal");
    assert_eq!(profile_name("work profile"), "Work profile");
    assert_eq!(agent_options(&roster())[2].value, "p-notes");
}

#[test]
fn a_profile_name_must_be_new_and_short_and_browsing_follows_the_tool_rule() {
    use kanto_contracts::tools::policy::{ToolApproval, ToolPolicy};
    let roster = roster();
    assert_eq!(name_problem("  ", &roster, None), Some("Give it a name."));
    assert_eq!(
        name_problem("Reading Notes", &roster, None),
        Some("That name is taken.")
    );
    assert_eq!(
        name_problem("Reading notes", &roster, Some("p-notes")),
        None,
        "its own name"
    );
    assert_eq!(
        name_problem(&"x".repeat(65), &roster, None),
        Some("Use up to 64 letters.")
    );
    assert_eq!(name_problem("Writing", &roster, None), None);

    let view = ToolPolicyView {
        tools: vec![BROWSER_TOOL.into()],
        revision: 4,
        policy: ToolPolicy::default(),
    };
    let off = browsing_policy(&view, false);
    assert_eq!(off.expected_revision, 4);
    assert_eq!(off.policy.approval(BROWSER_TOOL), ToolApproval::Off);
    let model = Model {
        policy: Some(ToolPolicyView {
            policy: off.policy.clone(),
            ..view.clone()
        }),
        ..Model::default()
    };
    assert_eq!(model.browsing(), Some(false));
    // Back on, the rule says only what the tool does anyway, so it goes.
    let on = browsing_policy(
        &ToolPolicyView {
            policy: off.policy,
            ..view
        },
        true,
    );
    assert!(on.policy.rules.is_empty());
    assert_eq!(Model::default().browsing(), None);
}

#[test]
fn deleting_a_profile_closes_its_page_and_clearing_is_remembered() {
    let mut model = Model {
        roster: Some(roster()),
        ..Model::default()
    };
    model.open(ProfileDialog::Existing("p-notes".into()));
    assert_eq!(model.name, "Reading notes");
    let change = Change::Roster(BrowserProfileChange::Delete {
        id: "p-notes".into(),
    });
    assert_eq!(model.begin(change), Some(1));
    let mut saved = roster();
    saved.revision = 2;
    saved.profiles.retain(|profile| profile.id != "p-notes");
    model.finish(Some(Saved::Roster(saved)));
    assert!(model.dialog.is_none() && model.error.is_none());
    assert_eq!(model.begin(Change::Clear), Some(2));
    model.finish(None);
    assert_eq!(model.error, Some("Couldn't clear browsing data"));
    assert!(!model.cleared);
    assert_eq!(model.begin(Change::Clear), Some(2));
    model.finish(Some(Saved::Cleared));
    assert!(model.cleared);
}

#[test]
fn a_profile_row_shows_its_folder_on_the_machine() {
    let mut notes = profile("p-notes", "reading notes");
    notes.folder_path = Some("/home/a/.local/share/kanto/browser/p-notes".into());
    assert_eq!(
        profile_meta(
            &notes,
            true,
            Some(BrowserGrant::ReadOnly),
            Some("/home/a"),
            false
        ),
        "Default · ~/.local/share/kanto/browser/p-notes"
    );
    assert_eq!(
        profile_meta(
            &notes,
            false,
            Some(BrowserGrant::ReadOnly),
            Some("/home/a/"),
            true
        ),
        "~/.local/share/kanto/browser/p-notes · Agents can: look"
    );
    // Before home is known, or outside it, the folder stays as reported.
    assert_eq!(
        profile_meta(&notes, false, None, None, false),
        "/home/a/.local/share/kanto/browser/p-notes"
    );
    assert_eq!(home_relative("/home/ab/x", Some("/home/a")), "/home/ab/x");
    assert_eq!(home_relative("/home/a", Some("/home/a")), "~");
    // Without a reported folder the row says only the rest.
    assert_eq!(
        profile_meta(
            &profile("sandbox", "sandbox"),
            false,
            None,
            Some("/home/a"),
            false
        ),
        ""
    );
}
