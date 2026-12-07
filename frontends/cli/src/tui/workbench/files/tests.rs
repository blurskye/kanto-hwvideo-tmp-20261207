use super::*;
use crossterm::event::KeyEvent;
use kanto_contracts::projects::editor::FileRevision;
use ratatui::{backend::TestBackend, style::Color, Terminal};

fn key(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}
fn ctrl(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::CONTROL))
}
fn press(files: &mut Files, code: KeyCode) -> Option<FileRequest> {
    files.handle_input(&key(code), "grant".into())
}
fn listing(request: FileRequest, entries: &[(&str, EntryKind)]) -> FileReply {
    let FileRequest::List { id, request } = request else {
        panic!("expected directory request")
    };
    FileReply::List {
        id,
        result: Ok(DirectoryListing::Page(DirectoryPage {
            target: request.target.clone(),
            revision: DirectoryRevision("ab".repeat(32)),
            entries: entries
                .iter()
                .map(|(name, kind)| DirectoryEntry {
                    name: (*name).into(),
                    kind: *kind,
                })
                .collect(),
            next_cursor: None,
            scan_truncated: false,
            skipped_non_utf8: 0,
            skipped_unsafe_names: 0,
        })),
        request,
    }
}
fn root(entries: &[(&str, EntryKind)]) -> Files {
    let mut files = Files::default();
    let request = files.poll_listing("grant".into()).unwrap();
    files.apply(listing(request, entries)).unwrap();
    files
}
fn paths(files: &Files) -> Vec<String> {
    files
        .browser
        .rows()
        .iter()
        .filter(|r| r.kind.is_some())
        .map(|r| r.path.clone())
        .collect()
}
fn load_selected(files: &mut Files, entries: &[(&str, EntryKind)]) {
    let request = press(files, KeyCode::Right).expect("lazy directory load");
    files.apply(listing(request, entries)).unwrap();
}
fn open(files: &mut Files, path: &str, content: &str) {
    let FileRequest::Open { id, target } = files
        .begin_open("grant".into(), path.into())
        .unwrap()
        .unwrap()
    else {
        panic!("open")
    };
    files
        .apply(FileReply::Open {
            id,
            target: target.clone(),
            result: Ok(FileSnapshot {
                target,
                content: content.into(),
                revision: FileRevision("ab".repeat(32)),
            }),
        })
        .unwrap();
}
fn paint(files: &Files, width: u16, height: u16, no_color: bool) -> ratatui::buffer::Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| draw(frame, Rect::new(0, 0, width, height), files, no_color, true))
        .unwrap();
    terminal.backend().buffer().clone()
}
fn text(buffer: &ratatui::buffer::Buffer) -> String {
    buffer.content.iter().map(|c| c.symbol()).collect()
}

#[test]
fn saved_editor_preferences_apply_atomically_without_source_undo_or_ime_loss() {
    let mut files = Files::default();
    open(&mut files, "日本.rs", "a\r\n👩‍💻\n");
    open(&mut files, "two.rs", "second\n");
    assert_eq!(files.tabs[0].modal.label(), "PLAIN");
    files.tabs[0].buffer.insert(0, "literal 日本").unwrap();
    let exact = files.tabs[0].buffer.source();
    let revision = files.tabs[0].buffer.revision();
    files.tabs[1].buffer.start_composition();
    files.tabs[1].buffer.update_composition("編集中".into());
    let vim = kanto_contracts::configuration::EditorPreferences {
        vim_mode: true,
        ..Default::default()
    };
    assert!(files.apply_editor_preferences(vim.clone()).is_err());
    assert_eq!(files.tabs[0].modal.label(), "PLAIN");
    assert_eq!(files.tabs[1].buffer.preedit(), "編集中");
    files.tabs[1].buffer.commit_composition("編集中").unwrap();
    files.apply_editor_preferences(vim).unwrap();
    assert_eq!(files.tabs[0].modal.label(), "NORMAL");
    assert_eq!(files.tabs[1].modal.label(), "NORMAL");
    assert_eq!(files.tabs[0].buffer.source(), exact);
    assert_eq!(files.tabs[0].buffer.revision(), revision);
    assert!(files.tabs[0].buffer.can_undo());
    files.tabs[0].buffer.undo(revision).unwrap();
    assert_eq!(files.tabs[0].buffer.source(), "a\r\n👩‍💻\n");
    files.apply_editor_preferences(Default::default()).unwrap();
    assert_eq!(files.tabs[1].modal.label(), "PLAIN");
}
#[test]
fn uncertain_external_editor_blocks_edits_and_reconciles_only_with_exact_owner_read() {
    let mut files = Files::default();
    open(&mut files, "日本.rs", "a\r\ne\u{301}\n");
    files.tabs[0].external_unknown = true;
    files.tabs[0].external_stopped = true;
    assert!(!files.can_retire());
    assert!(files.notice().is_empty());
    assert!(press(&mut files, KeyCode::Char('x')).is_none());
    assert_eq!(files.notice(), CHECK_FILE);
    files.message = OPEN_FILE.into();
    assert!(files
        .handle_input(&Event::Paste("blocked".into()), "grant".into())
        .is_none());
    assert_eq!(
        files.notice(),
        OPEN_FILE,
        "later input cannot replace another action notice"
    );
    assert!(files.begin_save().is_err());
    assert_eq!(files.tabs[0].buffer.source(), "a\r\ne\u{301}\n");
    let FileRequest::ExternalInspect { file, read, target } =
        press(&mut files, KeyCode::F(3)).unwrap()
    else {
        panic!("read only reconciliation")
    };
    let snapshot = FileSnapshot {
        target,
        revision: FileRevision("cd".repeat(32)),
        content: "other\r\n".into(),
    };
    assert!(files
        .apply(FileReply::ExternalInspect {
            file: file + 1,
            read,
            result: Ok(snapshot.clone())
        })
        .is_err());
    files.tabs[0].external_stopped = false;
    files
        .apply(FileReply::ExternalInspect {
            file,
            read,
            result: Ok(snapshot.clone()),
        })
        .unwrap();
    assert!(
        files.tabs[0].external_unknown,
        "disk read alone cannot prove native process stop"
    );
    assert_eq!(files.notice(), CHECK_FILE);
    files.tabs[0].external_stopped = true;
    let FileRequest::ExternalInspect { read, .. } = files.reconcile().unwrap() else {
        panic!("check");
    };
    files
        .apply(FileReply::ExternalInspect {
            file,
            read,
            result: Ok(snapshot),
        })
        .unwrap();
    assert!(files.tabs[0].conflict);
    assert_eq!(files.notice(), CHANGED_FILE);
    assert!(!files.tabs[0].external_unknown);
    assert_eq!(files.tabs[0].buffer.source(), "a\r\ne\u{301}\n");
    assert!(
        files.begin_save().is_err(),
        "comparison required; no overwrite or launch replay"
    );
}
#[test]
fn nested_expansion_collapse_and_reexpansion_retain_exact_path_and_cache() {
    let mut files = root(&[("a", EntryKind::Directory), ("z.rs", EntryKind::File)]);
    press(&mut files, KeyCode::Down);
    load_selected(&mut files, &[("nested", EntryKind::Directory)]);
    assert_eq!(files.browser.selected, "a");
    assert!(press(&mut files, KeyCode::Right).is_none());
    assert_eq!(files.browser.selected, "a/nested");
    load_selected(&mut files, &[("日本.rs", EntryKind::File)]);
    press(&mut files, KeyCode::Right);
    assert_eq!(files.browser.selected, "a/nested/日本.rs");
    press(&mut files, KeyCode::Left);
    assert_eq!(files.browser.selected, "a/nested");
    press(&mut files, KeyCode::Left);
    assert!(!paths(&files).contains(&"a/nested/日本.rs".into()));
    assert!(
        press(&mut files, KeyCode::Right).is_none(),
        "cached expansion must not list again"
    );
    assert!(paths(&files).contains(&"a/nested/日本.rs".into()));
    press(&mut files, KeyCode::Home);
    assert_eq!(files.browser.selected, "");
    assert!(press(&mut files, KeyCode::Left).is_none());
    assert_eq!(paths(&files), [""]);
    assert!(press(&mut files, KeyCode::Right).is_none());
    assert!(paths(&files).contains(&"a/nested/日本.rs".into()));
    assert!(files.poll_listing("grant".into()).is_none());
}
#[test]
fn identical_names_in_different_parents_open_the_exact_selected_path() {
    let mut files = root(&[("a", EntryKind::Directory), ("b", EntryKind::Directory)]);
    press(&mut files, KeyCode::Down);
    load_selected(&mut files, &[("same.rs", EntryKind::File)]);
    files.browser.selected = "b".into();
    load_selected(&mut files, &[("same.rs", EntryKind::File)]);
    press(&mut files, KeyCode::Right);
    let FileRequest::Open { target, .. } = press(&mut files, KeyCode::Enter).unwrap() else {
        panic!("open")
    };
    assert_eq!(target.path, "b/same.rs");
    assert!(paths(&files).contains(&"a/same.rs".into()));
    assert!(paths(&files).contains(&"b/same.rs".into()));
}
#[test]
fn collapsed_inflight_reply_and_reexpanded_old_reply_are_rejected() {
    let mut files = root(&[("a", EntryKind::Directory)]);
    press(&mut files, KeyCode::Down);
    let old = press(&mut files, KeyCode::Right).unwrap();
    let old_reply = listing(old, &[("old", EntryKind::File)]);
    press(&mut files, KeyCode::Left);
    let new = press(&mut files, KeyCode::Right).unwrap();
    assert!(matches!(
        files.apply(old_reply),
        Err(ClientError::StaleContext)
    ));
    files
        .apply(listing(new, &[("new", EntryKind::File)]))
        .unwrap();
    assert_eq!(paths(&files), ["", "a", "a/new"]);
}
#[test]
fn refresh_retires_descendants_and_their_inflight_responses() {
    let mut files = root(&[("a", EntryKind::Directory)]);
    files.browser.selected = "a".into();
    load_selected(&mut files, &[("nested", EntryKind::Directory)]);
    press(&mut files, KeyCode::Right);
    let old = press(&mut files, KeyCode::Right).unwrap();
    files.browser.selected = "a".into();
    let refreshed = press(&mut files, KeyCode::Char('r')).unwrap();
    assert!(matches!(
        files.apply(listing(old, &[("late", EntryKind::File)])),
        Err(ClientError::StaleContext)
    ));
    files
        .apply(listing(refreshed, &[("nested", EntryKind::Symlink)]))
        .unwrap();
    assert_eq!(paths(&files), ["", "a", "a/nested"]);
    files.browser.selected = "a/nested".into();
    assert!(press(&mut files, KeyCode::Right).is_none());
    assert!(press(&mut files, KeyCode::Enter).is_none());
    assert!(files.browser.error.as_deref().unwrap().contains("Symlink"));
}
#[test]
fn child_cannot_reenter_a_parent_refresh_with_old_row_authority() {
    let mut files = root(&[("a", EntryKind::Directory)]);
    let refresh = press(&mut files, KeyCode::Char('r')).unwrap();
    files.browser.selected = "a".into();
    assert!(press(&mut files, KeyCode::Right).is_none());
    assert!(press(&mut files, KeyCode::Char('r')).is_none());
    assert!(files.browser.error.is_none());
    files
        .apply(listing(refresh, &[("a", EntryKind::Symlink)]))
        .unwrap();
    assert!(press(&mut files, KeyCode::Right).is_none());
    assert!(press(&mut files, KeyCode::Enter).is_none());
    assert_eq!(paths(&files), ["", "a"]);
}
#[test]
fn refresh_preserves_surviving_direct_child_selection_not_index() {
    let mut files = root(&[("a", EntryKind::File), ("b", EntryKind::File)]);
    files.browser.selected = "b".into();
    let request = press(&mut files, KeyCode::Char('r')).unwrap();
    files
        .apply(listing(
            request,
            &[("b", EntryKind::File), ("c", EntryKind::File)],
        ))
        .unwrap();
    assert_eq!(files.browser.selected, "b");
    let request = press(&mut files, KeyCode::Char('r')).unwrap();
    files
        .apply(listing(request, &[("c", EntryKind::File)]))
        .unwrap();
    assert_eq!(files.browser.selected, "");
}
#[test]
fn revoke_clears_all_names_and_pending_requests_without_touching_dirty_buffers() {
    let mut files = root(&[
        ("private", EntryKind::Directory),
        ("secret", EntryKind::File),
    ]);
    files.browser.selected = "private".into();
    let old = press(&mut files, KeyCode::Right).unwrap();
    let request = files
        .begin_list("grant".into(), String::new(), false)
        .unwrap();
    let FileRequest::List { id, request } = request else {
        panic!("list")
    };
    open(&mut files, "kept.rs", "unsaved source");
    files.tabs[0].buffer.insert(0, "dirty ").unwrap();
    files
        .apply(FileReply::List {
            id,
            request,
            result: Err(ClientError::Forbidden),
        })
        .unwrap();
    assert_eq!(paths(&files), [""]);
    assert!(matches!(
        files.apply(listing(old, &[("late", EntryKind::File)])),
        Err(ClientError::StaleContext)
    ));
    assert!(files.tabs[0].buffer.source().contains("unsaved source"));
    assert!(files.tabs[0].buffer.dirty());
    let shown = text(&paint(&files, 120, 20, false));
    assert!(!shown.contains("secret"));
    assert!(!shown.contains("private"));
}
#[test]
fn project_transition_rejects_old_target_even_with_same_path() {
    let mut files = Files::default();
    let old = files.poll_listing("grant".into()).unwrap();
    let new = files.poll_listing("other-grant".into()).unwrap();
    assert!(matches!(
        files.apply(listing(old, &[("foreign", EntryKind::File)])),
        Err(ClientError::StaleContext)
    ));
    files
        .apply(listing(new, &[("current", EntryKind::File)]))
        .unwrap();
    assert_eq!(paths(&files), ["", "current"]);
}
#[test]
fn page_cursor_is_per_directory_and_wire_order_is_not_display_order() {
    let mut files = root(&[("a-file", EntryKind::File), ("z-dir", EntryKind::Directory)]);
    assert_eq!(paths(&files), ["", "z-dir", "a-file"]);
    let request = files
        .begin_list("grant".into(), String::new(), false)
        .unwrap();
    let FileRequest::List { id, request } = request else {
        panic!("list")
    };
    let entries: Vec<_> = (0..MAX_PAGE_ENTRIES)
        .map(|i| DirectoryEntry {
            name: format!("f{i:03}"),
            kind: EntryKind::File,
        })
        .collect();
    let revision = DirectoryRevision("ab".repeat(32));
    let cursor = DirectoryCursor {
        target: request.target.clone(),
        revision: revision.clone(),
        after: "f127".into(),
    };
    files
        .apply(FileReply::List {
            id,
            result: Ok(DirectoryListing::Page(DirectoryPage {
                target: request.target.clone(),
                revision,
                entries,
                next_cursor: Some(cursor.clone()),
                scan_truncated: true,
                skipped_non_utf8: 2,
                skipped_unsafe_names: 1,
            })),
            request,
        })
        .unwrap();
    files.browser.selected = "f005".into();
    let more = press(&mut files, KeyCode::Char('m')).unwrap();
    let FileRequest::List { request, .. } = &more else {
        panic!("list")
    };
    assert_eq!(request.cursor.as_ref(), Some(&cursor));
    assert!(
        press(&mut files, KeyCode::Char('m')).is_none(),
        "no duplicate pending page"
    );
    files
        .apply(listing(more, &[("f128", EntryKind::File)]))
        .unwrap();
    assert_eq!(files.browser.selected, "f005");
    assert_eq!(paths(&files).len(), 130);
}
#[test]
fn failed_refresh_keeps_the_listing_and_selection_until_recovery() {
    let mut files = root(&[("a", EntryKind::Directory)]);
    let request = press(&mut files, KeyCode::Char('r')).unwrap();
    let FileRequest::List { id, request } = request else {
        panic!("list")
    };
    files
        .apply(FileReply::List {
            id,
            request,
            result: Err(ClientError::InvalidResponse),
        })
        .unwrap();
    assert_eq!(paths(&files), ["", "a"]);
    files.browser.selected = "a".into();
    let refresh = files
        .begin_list("grant".into(), String::new(), false)
        .unwrap();
    let FileRequest::List { id, request } = refresh else {
        panic!("list")
    };
    files
        .apply(FileReply::List {
            id,
            request,
            result: Err(ClientError::Offline),
        })
        .unwrap();
    assert_eq!(paths(&files), ["", "a"]);
    assert_eq!(files.browser.selected, "a");
    assert!(!text(&paint(&files, 80, 20, false)).contains("retry"));
    let refresh = files
        .begin_list("grant".into(), String::new(), false)
        .unwrap();
    files
        .apply(listing(
            refresh,
            &[("a", EntryKind::Directory), ("b", EntryKind::File)],
        ))
        .unwrap();
    assert_eq!(paths(&files), ["", "a", "b"]);
    assert_eq!(files.browser.selected, "a");
}
#[test]
fn stale_page_restarts_only_the_same_folder_keeps_rows_and_selection() {
    let mut files = Files::default();
    let first = files.poll_listing("grant".into()).unwrap();
    let names: Vec<_> = (0..MAX_PAGE_ENTRIES)
        .map(|index| format!("file-{index:03}"))
        .collect();
    let entries: Vec<_> = names
        .iter()
        .map(|name| (name.as_str(), EntryKind::File))
        .collect();
    let mut reply = listing(first, &entries);
    if let FileReply::List {
        result: Ok(DirectoryListing::Page(page)),
        ..
    } = &mut reply
    {
        page.next_cursor = Some(DirectoryCursor {
            target: page.target.clone(),
            revision: page.revision.clone(),
            after: names.last().unwrap().clone(),
        });
    }
    files.apply(reply).unwrap();
    files.browser.selected = names[0].clone();
    let FileRequest::List { id, request } = press(&mut files, KeyCode::Char('m')).unwrap() else {
        panic!("next page")
    };
    files
        .apply(FileReply::List {
            id,
            request,
            result: Ok(DirectoryListing::StaleCursor),
        })
        .unwrap();
    assert_eq!(paths(&files).len(), entries.len() + 1);
    assert_eq!(&files.browser.selected, &names[0]);
    let first_page = files.poll_listing("grant".into()).unwrap();
    assert!(
        matches!(&first_page, FileRequest::List { request, .. } if request.target.path.is_empty() && request.cursor.is_none())
    );
    files.apply(listing(first_page, &entries)).unwrap();
    assert_eq!(&files.browser.selected, &names[0]);
}

#[test]
fn tree_viewport_tracks_selection_and_paging_without_moving_the_buffer() {
    let names: Vec<_> = (0..50).map(|i| format!("row-{i:02}")).collect();
    let entries: Vec<_> = names
        .iter()
        .map(|s| (s.as_str(), EntryKind::File))
        .collect();
    let mut files = root(&entries);
    let _ = paint(&files, 120, 16, false);
    press(&mut files, KeyCode::End);
    let shown = text(&paint(&files, 120, 16, false));
    assert!(shown.contains("row-49"));
    assert!(!shown.contains("row-00"));
    assert!(
        shown.contains("Explorer"),
        "root header stays visible while its children scroll"
    );
    let FileRequest::Open { target, .. } = press(&mut files, KeyCode::Enter).unwrap() else {
        panic!("open selected row")
    };
    assert_eq!(target.path, "row-49");
    files.browser.focused = true;
    press(&mut files, KeyCode::PageUp);
    assert_ne!(files.browser.selected, "row-49");
    press(&mut files, KeyCode::Home);
    assert!(text(&paint(&files, 120, 16, false)).contains("row-00"));
}
#[test]
fn tree_wide_narrow_tiny_unicode_and_no_color_render_without_nested_boxes() {
    let mut files = root(&[("日本", EntryKind::Directory), ("👩‍💻.rs", EntryKind::File)]);
    open(&mut files, "source.rs", "literal editor source");
    files.browser.focused = true;
    files.browser.selected = "日本".into();
    load_selected(&mut files, &[("é.rs", EntryKind::File)]);
    let wide = paint(&files, 120, 20, false);
    assert!(text(&wide).contains("literal editor source"));
    assert!(text(&wide).contains("é.rs"));
    assert!(text(&wide).contains("└─"));
    // Default 28 columns + one divider; explicit widths still clamp to28..60.
    assert_eq!(editor_area(Rect::new(0, 0, 120, 20), &files.browser).x, 29);
    assert_eq!(wide[(1, 0)].symbol(), "");
    assert_eq!(
        wide[(3, 1)].symbol(),
        "",
        "root children indent beneath Files, not beside it"
    );
    assert_eq!(wide[(5, 1)].symbol(), "日");
    assert_eq!(wide[(27, 1)].bg, theme::SELECTED);
    let narrow = paint(&files, 60, 20, false);
    assert!(text(&narrow).contains("Explorer"));
    assert!(!text(&narrow).contains("literal editor source"));
    press(&mut files, KeyCode::Esc);
    assert!(text(&paint(&files, 60, 20, false)).contains("literal editor source"));
    files.handle_input(&ctrl(KeyCode::Char('e')), "grant".into());
    for (width, height) in [(1, 1), (2, 3), (10, 5), (60, 20), (69, 20), (120, 20)] {
        let frame = paint(&files, width, height, true);
        assert!(frame
            .content
            .iter()
            .all(|c| c.fg == Color::Reset && c.bg == Color::Reset));
    }
    files.set_explorer_width(60);
    let editor = editor_area(Rect::new(0, 0, 69, 20), &files.browser);
    assert_eq!(editor.width, 40);
    assert_eq!(editor.x, 29);
}
#[test]
fn compact_tree_has_one_root_header_and_quiet_inactive_selection_without_ids() {
    let mut files = root(&[("greeting.rs", EntryKind::File)]);
    files.browser.selected = "greeting.rs".into();
    open(&mut files, "greeting.rs", "saved\r\nliteral ▎界é\n");
    files.tabs[0].buffer.insert(0, "dirty ").unwrap();
    let address = &files.tabs[0].buffer as *const _;
    let source = files.tabs[0].buffer.source();
    let revision = files.tabs[0].buffer.revision();
    let inactive = paint(&files, 80, 20, false);
    let tree: String = (0..18)
        .flat_map(|y| (0..28).map(move |x| (x, y)))
        .map(|point| inactive[point].symbol())
        .collect();
    assert_eq!(tree.matches("Explorer").count(), 1);
    for decoration in ["grant", " /", "· greeting.rs"] {
        assert!(!tree.contains(decoration), "{decoration}");
    }
    assert_eq!(inactive[(5, 1)].symbol(), "g");
    assert_eq!(inactive[(27, 1)].bg, theme::RAISED);
    assert!(!inactive[(5, 1)].modifier.contains(Modifier::BOLD));
    assert_eq!(
        editor_area(Rect::new(0, 0, 80, 20), &files.browser).width,
        51
    );
    files.handle_input(&ctrl(KeyCode::Char('e')), "grant".into());
    let active = paint(&files, 80, 20, false);
    assert_eq!(active[(5, 1)].symbol(), "g");
    assert_eq!(active[(27, 1)].bg, theme::SELECTED);
    assert!(active[(5, 1)].modifier.contains(Modifier::BOLD));
    for no_color in [false, true] {
        let frame = paint(&files, 80, 20, no_color);
        assert_eq!(frame[(1, 0)].symbol(), "");
        if no_color {
            assert!(frame
                .content
                .iter()
                .all(|cell| cell.fg == Color::Reset && cell.bg == Color::Reset));
        }
    }
    assert_eq!(&files.tabs[0].buffer as *const _, address);
    assert_eq!(files.tabs[0].buffer.source(), source);
    assert_eq!(files.tabs[0].buffer.revision(), revision);
    files.tabs[0].buffer.undo(revision).unwrap();
    assert_eq!(files.tabs[0].buffer.source(), "saved\r\nliteral ▎界é\n");
}

#[test]
fn indented_tree_keeps_deep_unicode_names_exact_paths_and_unavailable_facts() {
    let mut files = root(&[("d", EntryKind::Directory)]);
    for depth in 1..=12 {
        files.browser.selected = vec!["d"; depth].join("/");
        load_selected(
            &mut files,
            if depth == 12 {
                &[("leaf▎é.rs", EntryKind::File)]
            } else {
                &[("d", EntryKind::Directory)]
            },
        );
    }
    press(&mut files, KeyCode::End);
    let selected = format!("{}/leaf▎é.rs", vec!["d"; 12].join("/"));
    assert_eq!(files.browser.selected, selected);
    let rows = files.browser.rows();
    assert_eq!(rows.last().unwrap().depth, 13);
    let shown = text(&paint(&files, 80, 12, false));
    assert!(shown.contains("Explorer"));
    assert!(shown.contains("…"));
    assert!(shown.contains("leaf▎é.rs"));
    press(&mut files, KeyCode::F(7));
    assert_eq!(
        files.path_form.as_deref(),
        Some(selected.as_str()),
        "indent/ellipsis never becomes a path"
    );
    press(&mut files, KeyCode::Esc);
    files.browser.revoke();
    assert!(!text(&paint(&files, 80, 12, false)).contains("Access unavailable"));
    assert!(!text(&paint(&files, 80, 12, false)).contains("leaf▎é.rs"));
    let unbound = Files::default();
    assert!(!text(&paint(&unbound, 80, 12, false)).contains("Project unavailable"));
}

#[test]
fn path_form_owns_navigation_and_prefills_exact_selected_path() {
    let mut files = root(&[("日本.rs", EntryKind::File)]);
    files.browser.selected = "日本.rs".into();
    press(&mut files, KeyCode::F(7));
    assert_eq!(files.path_form.as_deref(), Some("日本.rs"));
    assert!(files.input_is_modal());
    files.handle_input(&ctrl(KeyCode::Left), "grant".into());
    files.handle_input(&ctrl(KeyCode::Char('e')), "grant".into());
    assert!(files.input_is_modal());
    assert!(files.browser.focused);
    press(&mut files, KeyCode::Char('h'));
    assert_eq!(files.path_form.as_deref(), Some("日本.rsh"));
    press(&mut files, KeyCode::Esc);
    assert!(!files.input_is_modal());
}
#[test]
fn refused_open_shows_only_a_local_instruction() {
    let mut files = root(&[("README.md", EntryKind::File)]);
    let FileRequest::Open { id, target } = files
        .begin_open("grant".into(), "README.md".into())
        .unwrap()
        .unwrap()
    else {
        panic!("open");
    };
    files
        .apply(FileReply::Open {
            id,
            target,
            result: Err(ClientError::Refused {
                status: 422,
                message: "private open diagnostic".into(),
            }),
        })
        .unwrap();
    let frame = text(&paint(&files, 80, 24, false));
    assert_eq!(frame.matches(OPEN_FILE).count(), 1);
    assert!(!frame.contains("private open diagnostic"));
    assert!(files.tabs.is_empty());
}

#[test]
fn rejected_edit_keeps_bytes_undo_and_tab() {
    let mut files = Files::default();
    open(&mut files, "one.rs", "original");
    files.tabs[0].buffer.insert(0, "draft ").unwrap();
    let draft = files.tabs[0].buffer.source();
    let too_large = "x".repeat(kanto_contracts::projects::editor::MAX_FILE_BYTES);
    files.handle_input(&Event::Paste(too_large), "grant".into());
    assert_eq!(files.notice(), "Couldn't change the file.");
    assert!(files.close_selected().is_err());
    assert_eq!(files.tabs[0].buffer.source(), draft);
    files.handle_input(&ctrl(KeyCode::Char('z')), "grant".into());
    assert_eq!(files.tabs[0].buffer.source(), "original");
    assert!(files.notice().is_empty());
}

#[test]
fn omitted_names_do_not_make_an_empty_directory_claim() {
    let mut files = root(&[]);
    let refresh = files
        .begin_list("grant".into(), String::new(), false)
        .unwrap();
    let mut reply = listing(refresh, &[]);
    if let FileReply::List {
        result: Ok(DirectoryListing::Page(page)),
        ..
    } = &mut reply
    {
        page.skipped_non_utf8 = 1;
    }
    files.apply(reply).unwrap();
    assert_eq!(files.browser.rows().len(), 1);
    assert_eq!(
        files.browser.listing_summary().as_deref(),
        Some("1 name skipped")
    );
}

#[test]
fn dirty_tabs_undo_and_literal_content_survive_tree_navigation_and_unknown_save() {
    let mut files = root(&[("a", EntryKind::Directory)]);
    open(&mut files, "one.rs", "\u{1b}[31m日本\n  literal\t ");
    let id = files.tabs[0].id;
    let original = files.tabs[0].buffer.source();
    let buffer = &mut files.tabs[0].buffer;
    buffer.insert(buffer.revision(), "edit ").unwrap();
    let dirty = files.tabs[0].buffer.source();
    let FileRequest::Save {
        file, id: save_id, ..
    } = files.begin_save().unwrap()
    else {
        panic!("save")
    };
    files
        .apply(FileReply::Save {
            file,
            id: save_id,
            result: Err(ClientError::Offline),
        })
        .unwrap();
    files.handle_input(&ctrl(KeyCode::Char('e')), "grant".into());
    press(&mut files, KeyCode::Down);
    load_selected(&mut files, &[("child.rs", EntryKind::File)]);
    press(&mut files, KeyCode::Home);
    press(&mut files, KeyCode::Left);
    press(&mut files, KeyCode::Right);
    open(&mut files, "two.rs", "other");
    assert!(files
        .begin_open("grant".into(), "one.rs".into())
        .unwrap()
        .is_none());
    assert_eq!(files.tabs[files.selected].id, id);
    assert_eq!(files.tabs[files.selected].buffer.source(), dirty);
    assert!(files.tabs[files.selected]
        .pending
        .as_ref()
        .is_some_and(|save| { save.id == save_id && save.state == SaveState::Uncertain }));
    assert!(files.close_selected().is_err());
    files.handle_input(&ctrl(KeyCode::F(8)), "grant".into());
    assert!(files.discard.is_none());
    assert!(!files.can_retire());
    let FileRequest::Reconcile {
        file,
        read,
        id,
        target,
    } = press(&mut files, KeyCode::F(3)).unwrap()
    else {
        panic!("reconcile")
    };
    files
        .apply(FileReply::Reconcile {
            file,
            read,
            id,
            result: Ok(FileSnapshot {
                target,
                revision: FileRevision("cd".repeat(32)),
                content: dirty.clone(),
            }),
        })
        .unwrap();
    assert!(files.notice().is_empty());
    let buffer = &mut files.tabs[files.selected].buffer;
    assert!(buffer.can_undo());
    buffer.undo(buffer.revision()).unwrap();
    assert_eq!(buffer.source(), original);
    buffer
        .select(vec![kanto_frontend_shared::editor::Selection {
            anchor: 0,
            head: buffer.len(),
        }])
        .unwrap();
    files.handle_input(&ctrl(KeyCode::Char('c')), "grant".into());
    assert_eq!(
        files.copy.as_deref(),
        Some(original.as_str()),
        "copy is literal, never the sanitized paint"
    );
}
#[test]
fn an_undelivered_save_can_retry_its_exact_ticket_after_unchanged_read() {
    let mut files = Files::default();
    open(&mut files, "one.rs", "original");
    let original = files.tabs[0].buffer.saved_snapshot();
    files.tabs[0].buffer.insert(0, "edited ").unwrap();
    let FileRequest::Save { file, id, ticket } = files.begin_save().unwrap() else {
        panic!("save")
    };
    files
        .apply(FileReply::Save {
            file,
            id,
            result: Err(ClientError::Offline),
        })
        .unwrap();
    assert!(files.notice().is_empty());
    files.poll_listing("grant".into());
    let FileRequest::Reconcile { read: lost, .. } = files.poll_listing("grant".into()).unwrap()
    else {
        panic!("automatic read");
    };
    assert!(files.poll_listing("grant".into()).is_none());
    assert!(
        files.begin_save().is_err(),
        "don't repeat the write before checking"
    );
    let FileRequest::Reconcile { read, .. } = files.reconcile().unwrap() else {
        panic!("manual read");
    };
    assert!(files
        .apply(FileReply::Reconcile {
            file,
            read: lost,
            id,
            result: Ok(original.clone()),
        })
        .is_err());
    files
        .apply(FileReply::Reconcile {
            file,
            read,
            id,
            result: Ok(original),
        })
        .unwrap();
    assert_eq!(files.notice(), CHECK_FILE);
    let FileRequest::Save {
        file: retry_file,
        id: retry_id,
        ticket: retry,
    } = files.begin_save().unwrap()
    else {
        panic!("retry")
    };
    assert_eq!((retry_file, retry_id), (file, id));
    assert_eq!(retry.request, ticket.request);
    let saved = FileSnapshot {
        target: ticket.request.target.clone(),
        revision: FileRevision("cd".repeat(32)),
        content: ticket.request.content.clone(),
    };
    files
        .apply(FileReply::Save {
            file,
            id,
            result: Ok(SaveOutcome::Saved { file: saved }),
        })
        .unwrap();
    assert!(files.tabs[0].pending.is_none());
    assert!(!files.tabs[0].buffer.dirty());
    assert!(files.tabs[0].buffer.can_undo());
}
#[test]
fn unavailable_file_releases_uncertain_save_without_replaying_it() {
    let mut files = Files::default();
    open(&mut files, "one.rs", "original");
    files.tabs[0].buffer.insert(0, "edited ").unwrap();
    let FileRequest::Save { file, id, .. } = files.begin_save().unwrap() else {
        panic!("save")
    };
    files
        .apply(FileReply::Save {
            file,
            id,
            result: Err(ClientError::Offline),
        })
        .unwrap();
    let FileRequest::Reconcile { read, .. } = files.reconcile().unwrap() else {
        panic!("reconcile")
    };
    files
        .apply(FileReply::Reconcile {
            file,
            read,
            id,
            result: Err(ClientError::Rejected(FILE_UNAVAILABLE_STATUS)),
        })
        .unwrap();
    assert_eq!(files.tabs[0].buffer.source(), "edited original");
    assert_eq!(files.notice(), UNAVAILABLE_FILE);
    assert!(files.begin_save().is_err());
    files.handle_input(&ctrl(KeyCode::F(8)), "grant".into());
    assert!(matches!(
        press(&mut files, KeyCode::Enter),
        Some(FileRequest::Open { .. })
    ));
    assert!(files.can_retire());
}

#[test]
fn discard_requires_fresh_enter_and_exact_buffer_revision() {
    let mut files = Files::default();
    open(&mut files, "one.rs", "original");
    let buffer = &mut files.tabs[0].buffer;
    buffer.insert(buffer.revision(), "dirty ").unwrap();
    files.handle_input(&ctrl(KeyCode::F(8)), "grant".into());
    assert!(files.discard.is_some());
    let mut repeated = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    repeated.kind = KeyEventKind::Repeat;
    assert!(files
        .handle_input(&Event::Key(repeated), "grant".into())
        .is_none());
    assert!(files.discard.is_some());
    let buffer = &mut files.tabs[0].buffer;
    buffer.insert(buffer.revision(), "new ").unwrap();
    assert!(press(&mut files, KeyCode::Enter).is_none());
    assert!(files.tabs[0].buffer.dirty());
    assert!(files.discard.is_none());
}

#[test]
fn directory_depth_and_count_limits_refuse_without_recursive_requests() {
    let mut files = root(&[("d", EntryKind::Directory)]);
    for depth in 1..=32 {
        let path = vec!["d"; depth].join("/");
        files.browser.selected = path;
        load_selected(&mut files, &[("d", EntryKind::Directory)]);
        assert!(files.poll_listing("grant".into()).is_none());
    }
    files.browser.selected = vec!["d"; 33].join("/");
    assert!(press(&mut files, KeyCode::Right).is_none());
    assert_eq!(
        files.browser.error.as_deref(),
        Some("Folder depth limit reached.")
    );

    let mut files = Files::default();
    let mut request = files.poll_listing("grant".into()).unwrap();
    for page in 0..2 {
        let FileRequest::List {
            id,
            request: captured,
        } = request
        else {
            panic!("list")
        };
        let entries = (page * 128..(page + 1) * 128)
            .map(|n| DirectoryEntry {
                name: format!("d{n:03}"),
                kind: EntryKind::Directory,
            })
            .collect();
        let revision = DirectoryRevision("ab".repeat(32));
        let next_cursor = (page == 0).then(|| DirectoryCursor {
            target: captured.target.clone(),
            revision: revision.clone(),
            after: "d127".into(),
        });
        files
            .apply(FileReply::List {
                id,
                request: captured.clone(),
                result: Ok(DirectoryListing::Page(DirectoryPage {
                    target: captured.target,
                    revision,
                    entries,
                    next_cursor,
                    scan_truncated: false,
                    skipped_non_utf8: 0,
                    skipped_unsafe_names: 0,
                })),
            })
            .unwrap();
        if page == 0 {
            request = press(&mut files, KeyCode::Char('m')).unwrap();
        } else {
            break;
        }
    }
    for index in 0..255 {
        files.browser.selected = format!("d{index:03}");
        load_selected(&mut files, &[]);
    }
    files.browser.selected = "d255".into();
    assert!(press(&mut files, KeyCode::Right).is_none());
    assert!(files
        .browser
        .error
        .as_deref()
        .unwrap()
        .contains("Folder limit reached"));
    files.browser.selected = "d000".into();
    press(&mut files, KeyCode::Enter);
    files.browser.selected = "d255".into();
    load_selected(&mut files, &[]);
    assert!(files.browser.error.is_none());
}
#[test]
fn retained_entry_budget_accepts_exact_limit_and_reports_one_more() {
    let mut files = Files::default();
    let mut request = files.poll_listing("grant".into()).unwrap();
    for page in 0..64 {
        let FileRequest::List {
            id,
            request: captured,
        } = request
        else {
            panic!("list")
        };
        let entries: Vec<_> = (page * 128..(page + 1) * 128)
            .map(|n| DirectoryEntry {
                name: format!("entry-{n:04}"),
                kind: if n == 0 {
                    EntryKind::Directory
                } else {
                    EntryKind::File
                },
            })
            .collect();
        let revision = DirectoryRevision("ab".repeat(32));
        let next_cursor = (page < 63).then(|| DirectoryCursor {
            target: captured.target.clone(),
            revision: revision.clone(),
            after: entries.last().unwrap().name.clone(),
        });
        files
            .apply(FileReply::List {
                id,
                request: captured.clone(),
                result: Ok(DirectoryListing::Page(DirectoryPage {
                    target: captured.target,
                    revision,
                    entries,
                    next_cursor,
                    scan_truncated: false,
                    skipped_non_utf8: 0,
                    skipped_unsafe_names: 0,
                })),
            })
            .unwrap();
        if page < 63 {
            request = press(&mut files, KeyCode::Char('m')).unwrap();
        } else {
            break;
        }
    }
    assert_eq!(paths(&files).len(), MAX_SCAN_ENTRIES + 1);
    files.browser.selected = "entry-0000".into();
    load_selected(&mut files, &[("over-limit", EntryKind::File)]);
    assert!(!paths(&files).contains(&"entry-0000/over-limit".into()));
    assert!(files
        .browser
        .error
        .as_deref()
        .unwrap()
        .contains("File limit reached"));
}
#[test]
fn f9_language_modal_precedes_vim_and_search_path_discard_keep_priority() {
    let mut files = Files::default();
    files
        .apply_editor_preferences(kanto_contracts::configuration::EditorPreferences {
            vim_mode: true,
            ..Default::default()
        })
        .unwrap();
    open(&mut files, "one.rs", "content");
    press(&mut files, KeyCode::F(9));
    assert!(files.tabs[0].language.is_modal());
    assert!(files.input_is_modal());
    assert!(files.discard.is_none());
    press(&mut files, KeyCode::Char('i'));
    assert_eq!(files.tabs[0].buffer.source(), "content");
    press(&mut files, KeyCode::Esc);
    assert!(!files.tabs[0].language.is_modal());
    files.handle_input(&ctrl(KeyCode::Char('f')), "grant".into());
    press(&mut files, KeyCode::F(9));
    assert!(files.tabs[0].search.is_some());
    assert!(!files.tabs[0].language.is_modal());
    press(&mut files, KeyCode::Esc);
    press(&mut files, KeyCode::F(7));
    press(&mut files, KeyCode::F(9));
    assert!(files.path_form.is_some());
    assert!(!files.tabs[0].language.is_modal());
    press(&mut files, KeyCode::Esc);
    files.handle_input(&ctrl(KeyCode::F(8)), "grant".into());
    press(&mut files, KeyCode::F(9));
    assert!(files.discard.is_some());
    assert!(!files.tabs[0].language.is_modal());
}
