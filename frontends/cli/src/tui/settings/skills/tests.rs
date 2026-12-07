use super::*;
use crate::tui::events::TabId;
use kanto_client::{connection::ResourceContext, http::HttpConnection};

fn request(project: Option<&str>, generation: u64) -> RequestOwner {
    let session = crate::connection::Session::new(
        HttpConnection::new("http://127.0.0.1:1", "fixture-only")
            .unwrap()
            .into(),
        ResourceContext {
            runtime_id: "1234567890abcdef1234567890abcdef".into(),
            principal_id: "owner".into(),
            project_directory_id: project.map(str::to_owned),
        },
    );
    RequestOwner::capture(TabId(1), &session, 1, generation, 7)
}
fn projects(project: Option<&str>) -> Vec<ProjectDirectory> {
    project
        .into_iter()
        .map(|id| ProjectDirectory {
            id: id.into(),
            label: id.into(),
            path: "/project".into(),
            record_id: None,
        })
        .collect()
}
fn press(owner: &mut Owner, code: KeyCode) -> Option<Action> {
    owner.input(&Event::Key(crossterm::event::KeyEvent::new(
        code,
        KeyModifiers::NONE,
    )))
}
fn copy(scope: SkillScope, updatable: bool) -> SkillCopy {
    SkillCopy {
        scope,
        path: "/x".into(),
        updatable,
    }
}
fn skill(name: &str, copies: Vec<SkillCopy>) -> SkillView {
    SkillView {
        name: name.into(),
        description: "d".into(),
        enabled: true,
        copies,
    }
}
/// An owner that already loaded `skills` while a chat in `project` was open.
fn loaded(project: Option<&str>, skills: Vec<SkillView>) -> Owner {
    let mut owner = Owner {
        visible: true,
        ..Default::default()
    };
    let job = owner
        .begin(
            request(project, 1),
            Operation::Load(project.map(str::to_owned)),
        )
        .unwrap();
    owner.accept(Outcome {
        owner: job.owner,
        result: Ok(Data::List(
            projects(project),
            skills,
            vec![],
            None,
            HashSet::new(),
        )),
    });
    owner
}

#[test]
fn project_targets_follow_the_panel_capture_not_the_startup_project() {
    for startup in [Some("startup"), None] {
        let mut owner = Owner::default();
        let job = owner
            .begin(
                request(startup, 1),
                Operation::Load(Some("chat-project".into())),
            )
            .unwrap();
        assert!(
            matches!(job.operation, Operation::Load(ref project) if project.as_deref() == Some("chat-project"))
        );
        owner.accept(Outcome {
            owner: job.owner,
            result: Ok(Data::List(
                projects(Some("chat-project")),
                vec![skill("a", vec![copy(SkillScope::Project, true)])],
                vec![],
                None,
                HashSet::new(),
            )),
        });
        let Some(Action::Request(Operation::Update(target))) =
            press(&mut owner, KeyCode::Char('u'))
        else {
            panic!()
        };
        assert_eq!(target.project_directory_id.as_deref(), Some("chat-project"));
        press(&mut owner, KeyCode::Char('d'));
        let Some(Action::Request(Operation::Remove(target))) =
            press(&mut owner, KeyCode::Char('y'))
        else {
            panic!()
        };
        assert_eq!(target.project_directory_id.as_deref(), Some("chat-project"));
        owner.mode = Mode::Choose {
            source: "/source".into(),
            index: 0,
            destination: None,
            found: vec![SkillPreview {
                git_commit: None,
                name: "b".into(),
                total_files: 0,
                description: String::new(),
                files: vec![],
                instructions: String::new(),
                has_scripts: false,
            }],
        };
        press(&mut owner, KeyCode::Right);
        let Some(Action::Request(Operation::Install(target))) = press(&mut owner, KeyCode::Enter)
        else {
            panic!()
        };
        assert_eq!(target.scope, SkillScope::Project);
        assert_eq!(target.project_directory_id.as_deref(), Some("chat-project"));
    }
}

#[test]
fn the_selected_copy_is_the_one_acted_on_and_remove_asks_first() {
    let mut owner = loaded(
        Some("p1"),
        vec![skill(
            "review",
            vec![
                copy(SkillScope::Project, false),
                copy(SkillScope::Personal, false),
            ],
        )],
    );
    assert!(press(&mut owner, KeyCode::Char('d')).is_none());
    assert!(owner.status.contains("Global"));
    assert!(press(&mut owner, KeyCode::Char('n')).is_none());
    assert!(matches!(owner.mode, Mode::List));
    press(&mut owner, KeyCode::Char('d'));
    let Some(Action::Request(Operation::Remove(target))) = press(&mut owner, KeyCode::Char('y'))
    else {
        panic!("remove was not requested");
    };
    assert_eq!(target.scope, SkillScope::Personal);
    assert_eq!(target.project_directory_id.as_deref(), Some("p1"));
}

#[test]
fn toggle_move_and_copy_need_the_other_place_to_be_free() {
    let mut owner = loaded(
        None,
        vec![skill("a", vec![copy(SkillScope::Personal, true)])],
    );
    let Some(Action::Request(Operation::Enable(request))) = press(&mut owner, KeyCode::Char('e'))
    else {
        panic!()
    };
    assert!(!request.enabled);
    assert!(press(&mut owner, KeyCode::Char('m')).is_none());
    assert!(owner.status.contains("Open a project"));
    assert!(matches!(
        press(&mut owner, KeyCode::Char('u')),
        Some(Action::Request(Operation::Update(_)))
    ));

    let mut owner = loaded(
        Some("p1"),
        vec![skill("a", vec![copy(SkillScope::Personal, false)])],
    );
    let Some(Action::Request(Operation::Transfer(request))) = press(&mut owner, KeyCode::Char('m'))
    else {
        panic!()
    };
    assert_eq!(
        (request.from, request.to, request.remove_original),
        (SkillScope::Personal, SkillScope::Project, true)
    );
    let Some(Action::Request(Operation::Transfer(request))) = press(&mut owner, KeyCode::Char('c'))
    else {
        panic!()
    };
    assert!(!request.remove_original);
    assert!(press(&mut owner, KeyCode::Char('u')).is_none());
    assert!(owner.status.contains("not installed from a source"));

    let mut both = loaded(
        Some("p1"),
        vec![skill(
            "a",
            vec![
                copy(SkillScope::Personal, false),
                copy(SkillScope::Project, false),
            ],
        )],
    );
    assert!(press(&mut both, KeyCode::Char('c')).is_none());
    assert!(both.status.contains("Both places"));
}

#[test]
fn install_previews_first_then_asks_where_to_put_it() {
    let mut owner = loaded(Some("Kanto"), vec![]);
    press(&mut owner, KeyCode::Char('i'));
    for c in "/tmp/pack".chars() {
        press(&mut owner, KeyCode::Char(c));
    }
    let Some(Action::Request(Operation::Preview(source))) = press(&mut owner, KeyCode::Enter)
    else {
        panic!()
    };
    assert_eq!(source, "/tmp/pack");

    let job = owner
        .begin(
            request(Some("Kanto"), 2),
            Operation::Preview(source.clone()),
        )
        .unwrap();
    owner.accept(Outcome {
        owner: job.owner,
        result: Ok(Data::Previews(
            source,
            vec![SkillPreview {
                git_commit: None,
                name: "alpha".into(),
                total_files: 0,
                description: "d".into(),
                files: vec![],
                instructions: String::new(),
                has_scripts: false,
            }],
        )),
    });
    assert!(matches!(owner.mode, Mode::Choose { .. }));
    press(&mut owner, KeyCode::Right);
    assert!(matches!(&owner.mode, Mode::Choose { destination: Some(id), .. } if id == "Kanto"));
    press(&mut owner, KeyCode::Char('g'));
    let Some(Action::Request(Operation::Install(install))) = press(&mut owner, KeyCode::Enter)
    else {
        panic!()
    };
    assert_eq!(
        (
            install.name.as_str(),
            install.scope,
            install.source.as_str()
        ),
        ("alpha", SkillScope::Personal, "/tmp/pack")
    );
}

#[test]
fn a_change_blocks_closing_and_a_finished_change_reloads_the_list() {
    let mut owner = loaded(
        None,
        vec![skill("a", vec![copy(SkillScope::Personal, false)])],
    );
    let job = owner
        .begin(
            request(None, 2),
            Operation::Remove(SkillTarget {
                name: "a".into(),
                scope: SkillScope::Personal,
                project_directory_id: None,
            }),
        )
        .unwrap();
    assert!(owner.blockers().pending_effect);
    assert!(owner
        .begin(request(None, 3), Operation::Load(None))
        .is_err());
    assert!(owner.accept(Outcome {
        owner: job.owner,
        result: Ok(Data::Changed),
    }));
    assert!(!owner.blockers().pending_effect);
}

#[test]
fn hub_skills_filter_open_and_copy_action_use_matching_typed_requests() {
    use crate::tui::settings::{
        hub::Section,
        root_tests::{pump, Loopback},
    };
    let daemon = Loopback::new(|path, body| {
        let value = match path {
            "/api/workspaces/list" => {
                assert_eq!(*body, serde_json::json!({}));
                let mut available = projects(Some("project"));
                available.extend(projects(Some("other")));
                serde_json::to_value(available).unwrap()
            }
            "/api/settings/skills/list" => {
                let request: SkillListingRequest =
                    serde_json::from_value(body["request"].clone()).unwrap();
                let entries = match request.scope {
                    SkillListingScope::Personal | SkillListingScope::AllProjects => Vec::new(),
                    SkillListingScope::Project(project) => {
                        assert!(matches!(project.as_str(), "project" | "other"));
                        [SkillScope::Project, SkillScope::Personal]
                            .into_iter()
                            .enumerate()
                            .map(|(precedence, scope)| SkillListingEntry {
                                target: SkillTarget {
                                    name: "review".into(),
                                    scope,
                                    project_directory_id: Some(project.clone()),
                                },
                                project_id: None,
                                path: copy(scope, true).path,
                                precedence: precedence as u8,
                                description: String::new(),
                                enabled: true,
                                updatable: true,
                                personal_copy: None,
                            })
                            .collect()
                    }
                };
                serde_json::to_value(SkillListingPage {
                    entries,
                    next_cursor: None,
                })
                .unwrap()
            }
            "/api/settings/skills/update" => {
                let target: SkillTarget = serde_json::from_value(body["target"].clone()).unwrap();
                assert_eq!(
                    target,
                    SkillTarget {
                        name: "review".into(),
                        scope: SkillScope::Personal,
                        project_directory_id: Some("other".into())
                    }
                );
                serde_json::Value::Null
            }
            _ => panic!("unexpected route {path}"),
        };
        (200, serde_json::to_vec(&value).unwrap())
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut app = daemon.app(&runtime);
    app.handle_paste("composer draft".into()).unwrap();
    app.open_settings_hub(Section::Skills).unwrap();
    pump(&mut app, |app| {
        app.selected().transcript.settings.skills.pending.is_none()
    });
    for code in [
        KeyCode::Char('f'),
        KeyCode::Down,
        KeyCode::Enter,
        KeyCode::Down,
        KeyCode::Enter,
        KeyCode::Up,
        KeyCode::Char('u'),
    ] {
        app.handle_event(Event::Key(crossterm::event::KeyEvent::new(
            code,
            KeyModifiers::NONE,
        )))
        .unwrap();
        if code == KeyCode::Enter || code == KeyCode::Char('u') {
            pump(&mut app, |app| {
                app.selected().transcript.settings.skills.pending.is_none()
            });
        }
    }
    assert_eq!(app.selected().editor.text(), "composer draft");
    assert!(matches!(
        app.selected().transcript.settings.skills.mode,
        Mode::List
    ));
    assert_eq!(
        daemon
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, _)| p.ends_with("/update"))
            .count(),
        1
    );
}

#[test]
fn filter_refresh_reconciles_the_highlight_by_project_id() {
    let mut owner = loaded(None, vec![]);
    owner.projects.extend(projects(Some("first")));
    owner.projects.extend(projects(Some("removed")));
    owner.projects.extend(projects(Some("kept")));
    press(&mut owner, KeyCode::Char('f'));
    for _ in 0..3 {
        press(&mut owner, KeyCode::Down);
    }

    owner.install_list(None, projects(Some("kept")), vec![], vec![]);
    assert!(matches!(
        press(&mut owner, KeyCode::Enter),
        Some(Action::Request(Operation::Load(Some(project)))) if project == "kept"
    ));
}

#[test]
fn cancelled_filter_and_stale_preview_preserve_selection_and_source_draft() {
    let mut owner = loaded(
        Some("p1"),
        vec![skill("review", vec![copy(SkillScope::Personal, true)])],
    );
    press(&mut owner, KeyCode::Char('f'));
    press(&mut owner, KeyCode::Up);
    press(&mut owner, KeyCode::Esc);
    assert_eq!(owner.project().as_deref(), Some("p1"));
    press(&mut owner, KeyCode::Char('i'));
    owner.input(&Event::Paste("/draft".into()));
    let Some(Action::Request(operation)) = press(&mut owner, KeyCode::Enter) else {
        panic!()
    };
    let job = owner.begin(request(Some("p1"), 2), operation).unwrap();
    owner.invalidate_read(&job.owner.session, 8);
    assert!(!owner.accept(Outcome {
        owner: job.owner,
        result: Ok(Data::Previews("/old".into(), vec![]))
    }));
    assert!(matches!(&owner.mode, Mode::Source(editor) if editor.text() == "/draft"));
}

#[test]
fn skill_groups_and_copy_details_render_at_both_sizes_and_without_color() {
    use ratatui::{
        backend::TestBackend,
        layout::Rect,
        style::{Color, Modifier},
        Terminal,
    };
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            let mut owner = loaded(
                Some("Kanto"),
                vec![skill(
                    "review",
                    vec![
                        SkillCopy {
                            path: "/personal/review".into(),
                            ..copy(SkillScope::Personal, true)
                        },
                        SkillCopy {
                            path: "/project/review".into(),
                            ..copy(SkillScope::Project, true)
                        },
                    ],
                )],
            );
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            for detail in [false, true] {
                if detail {
                    press(&mut owner, KeyCode::Enter);
                }
                terminal
                    .draw(|frame| {
                        let area = frame.area();
                        let footer = Rect::new(0, area.bottom() - 1, area.width, 1);
                        draw(
                            frame,
                            Rect {
                                height: area.height - 1,
                                ..area
                            },
                            footer,
                            &owner,
                            no_color,
                        );
                    })
                    .unwrap();
                let buffer = terminal.backend().buffer();
                let text: String = buffer.content.iter().map(|c| c.symbol()).collect();
                for label in ["Global", "Kanto", "review", "Overrides global"] {
                    assert!(text.contains(label), "{text}");
                }
                if detail {
                    for label in [
                        "Copies",
                        "/personal/review",
                        "/project/review",
                        "u update",
                        "d remove",
                    ] {
                        assert!(text.contains(label), "{text}");
                    }
                } else {
                    assert!(
                        !text.contains("Show skills for")
                            && !text.contains("STATE")
                            && text.contains("[✓] On")
                    );
                }
                assert!(buffer
                    .content
                    .iter()
                    .any(|c| c.modifier.contains(Modifier::BOLD)));
                if no_color {
                    assert!(buffer
                        .content
                        .iter()
                        .all(|c| c.fg == Color::Reset && c.bg == Color::Reset));
                }
                println!("Skills {width}x{height} NO_COLOR={no_color} detail={detail}\n{buffer:?}");
            }
        }
    }
}

pub(in crate::tui::settings) fn dump_scene(dir: &std::path::Path, app: &mut crate::tui::TuiApp) {
    let mut review = skill(
        "review",
        vec![
            SkillCopy {
                path: "~/.claude/skills/review".into(),
                ..copy(SkillScope::Personal, true)
            },
            SkillCopy {
                path: "/work/kanto/.claude/skills/review".into(),
                ..copy(SkillScope::Project, true)
            },
        ],
    );
    review.description = "Review changes before sending them for a second look".into();
    let mut personal = skill("review", vec![review.copies[0].clone()]);
    personal.description = "Review changes before sending them".into();
    let mut panel = Owner {
        visible: true,
        ..Default::default()
    };
    panel.install_list(
        None,
        projects(Some("Kanto")),
        vec![personal],
        vec![("Kanto".into(), vec![review])],
    );
    panel.selected = 1;
    app.selected_mut().transcript.settings.skills = panel;
    crate::tui::test_support::dump_scene(dir, "settings-skills", app);
    panel = std::mem::take(&mut app.selected_mut().transcript.settings.skills);
    press(&mut panel, KeyCode::Enter);
    app.selected_mut().transcript.settings.skills = panel;
    crate::tui::test_support::dump_scene(dir, "settings-skills-detail", app);
    app.selected_mut().transcript.settings.skills.project = Some("Kanto".into());
    app.selected_mut().transcript.settings.skills.mode = Mode::Choose {
        source: "https://example.test/skills.git".into(),
        index: 0,
        destination: None,
        found: [
            (
                "review",
                "Review changes before sending them for a second look",
            ),
            ("release-notes", "Draft release notes from merged changes"),
        ]
        .into_iter()
        .map(|(name, description)| SkillPreview {
            git_commit: None,
            name: name.into(),
            description: description.into(),
            files: vec![SkillFilePreview {
                path: "SKILL.md".into(),
                bytes: 1024,
            }],
            instructions: "Read the changes and check the tests.".into(),
            total_files: 1,
            has_scripts: false,
        })
        .collect(),
    };
    crate::tui::test_support::dump_scene(dir, "settings-skills-install", app);
    press(
        &mut app.selected_mut().transcript.settings.skills,
        KeyCode::Right,
    );
    crate::tui::test_support::dump_scene(dir, "settings-skills-install-project", app);
    press(
        &mut app.selected_mut().transcript.settings.skills,
        KeyCode::Char('g'),
    );
    crate::tui::test_support::dump_scene(dir, "settings-skills-install-global", app);
    app.selected_mut().transcript.settings.skills = loaded(None, vec![]);
    crate::tui::test_support::dump_scene(dir, "settings-skills-empty", app);
}

#[test]
fn failed_reload_keeps_the_installed_list_and_preview() {
    let mut owner = loaded(
        None,
        vec![skill("review", vec![copy(SkillScope::Personal, true)])],
    );
    let mut editor = Editor::default();
    editor.set("/draft");
    owner.mode = Mode::Source(editor);
    let job = owner
        .begin(request(None, 2), Operation::Load(Some("next".into())))
        .unwrap();
    assert!(!owner.accept(Outcome {
        owner: job.owner,
        result: Err(ClientError::Offline)
    }));
    assert!(owner.project.is_none());
    assert_eq!(owner.project().as_deref(), Some("next"));
    assert!(matches!(
        press(&mut owner, KeyCode::F(5)),
        Some(Action::Request(Operation::Load(Some(project)))) if project == "next"
    ));
    assert_eq!(owner.skills[0].name, "review");
    assert!(matches!(&owner.mode, Mode::Source(editor) if editor.text() == "/draft"));
    let job = owner
        .begin(request(None, 3), Operation::Load(None))
        .unwrap();
    owner.accept(Outcome {
        owner: job.owner,
        result: Ok(Data::List(vec![], vec![], vec![], None, HashSet::new())),
    });
    assert!(owner.skills.is_empty());
}

#[test]
fn uncertain_install_keeps_preview_and_does_not_install_again() {
    let mut owner = loaded(None, vec![]);
    let found = SkillPreview {
        git_commit: None,
        name: "review".into(),
        description: String::new(),
        total_files: 0,
        files: vec![],
        instructions: String::new(),
        has_scripts: false,
    };
    owner.mode = Mode::Choose {
        source: "/draft".into(),
        found: vec![found],
        index: 0,
        destination: None,
    };
    let Some(Action::Request(install)) = press(&mut owner, KeyCode::Enter) else {
        panic!()
    };
    let job = owner.begin(request(None, 2), install.clone()).unwrap();
    assert!(owner.accept(Outcome {
        owner: job.owner,
        result: Err(ClientError::Offline)
    }));
    assert!(owner.status.is_empty());
    assert!(matches!(&owner.mode, Mode::Choose { found, .. } if found[0].name == "review"));
    assert!(owner.skills.is_empty() && owner.begin(request(None, 3), install.clone()).is_err());

    let read = owner
        .begin(request(None, 4), Operation::Load(None))
        .unwrap();
    assert!(!owner.accept(Outcome {
        owner: read.owner,
        result: Ok(Data::List(vec![], vec![], vec![], None, HashSet::new()))
    }));
    let change = owner.begin(request(None, 5), install).unwrap();
    assert!(!owner.accept(Outcome {
        owner: change.owner,
        result: Err(ClientError::Forbidden)
    }));
    assert_eq!(owner.status, "Couldn't change the skill.");
    assert!(matches!(&owner.mode, Mode::Choose { source, .. } if source == "/draft"));
}
