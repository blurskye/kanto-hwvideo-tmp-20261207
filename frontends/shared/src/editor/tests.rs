//! Exercise the exported API without reaching into piece-table/history internals.
use crate::editor::{Buffer, BufferError, SaveTicket, Selection, ViewState};
use kanto_contracts::projects::editor::{FileRevision, FileSnapshot, FileTarget};

fn snapshot(content: &str) -> FileSnapshot {
    FileSnapshot {
        target: FileTarget {
            project_directory_id: "grant".into(),
            path: "file.rs".into(),
        },
        revision: FileRevision("ab".repeat(32)),
        content: content.into(),
    }
}

#[test]
fn borrowed_projections_keep_undo_and_save_checkpoint() {
    let source = "alpha\r\n日本🙂\n";
    let mut buffer = Buffer::open(snapshot(source)).unwrap();
    let original_selection = Selection { anchor: 5, head: 0 };
    buffer.select(vec![original_selection]).unwrap();
    buffer.insert(buffer.revision(), "e\u{301}").unwrap();
    let edited = "e\u{301}\r\n日本🙂\n";
    let retained_view = ViewState {
        top_line: 1,
        top_fraction: 0.25,
        left_column: 3,
        visible_lines: 8,
    };
    buffer.view = retained_view.clone();
    let revision = buffer.revision();
    let ticket: SaveTicket = buffer.save_ticket().unwrap();

    // Read APIs do not consume Undo or change selection.
    assert_eq!(buffer.slice(buffer.line_range(0)), "e\u{301}");
    assert_eq!(buffer.slice(buffer.line_range(1)), "日本🙂");
    assert_eq!(buffer.position(buffer.byte_at(1, 2)), (1, 2));
    assert_eq!(buffer.source(), edited);
    assert_eq!(buffer.selections(), &[Selection::caret(3)]);
    assert_eq!(buffer.revision(), revision);

    assert_eq!(buffer.view, retained_view);
    assert_eq!(buffer.selections(), &[Selection::caret(3)]);
    assert_eq!(buffer.revision(), revision);
    assert!(buffer.can_undo());
    assert!(buffer.dirty());

    // A previously captured save can finish after a newer edit.
    buffer.insert(buffer.revision(), "x").unwrap();
    let newer = "e\u{301}x\r\n日本🙂\n";
    let acknowledgement = FileSnapshot {
        target: buffer.target.clone(),
        revision: FileRevision("cd".repeat(32)),
        content: ticket.request.content.clone(),
    };
    assert!(buffer.acknowledge(&ticket, &acknowledgement));
    assert_eq!(buffer.source(), newer);
    assert_eq!(buffer.selections(), &[Selection::caret(4)]);
    assert!(buffer.dirty());
    assert!(buffer.undo(buffer.revision()).unwrap());
    assert_eq!(buffer.source(), edited);
    assert!(
        !buffer.dirty(),
        "Undo reaches the acknowledged saved checkpoint"
    );
    assert!(buffer.undo(buffer.revision()).unwrap());
    assert_eq!(buffer.source(), source);
    assert_eq!(buffer.selections(), &[original_selection]);
    assert!(
        buffer.dirty(),
        "original source is older than the saved checkpoint"
    );
    assert!(buffer.redo(buffer.revision()).unwrap());
    assert!(buffer.redo(buffer.revision()).unwrap());
    assert_eq!(buffer.source(), newer);
    assert_eq!(buffer.source_revision, acknowledgement.revision);
}

#[test]
fn composition_preserves_selections_and_commits_one_undo_transaction() {
    let mut buffer = Buffer::open(snapshot("one/two")).unwrap();
    let selections = vec![
        Selection { anchor: 3, head: 0 },
        Selection { anchor: 7, head: 4 },
    ];
    buffer.select(selections.clone()).unwrap();
    buffer.start_composition();
    buffer.update_composition("👩🏽‍".into());
    assert_eq!(buffer.source(), "one/two");
    assert_eq!(buffer.revision(), 0);

    assert!(buffer.composing());
    assert_eq!(buffer.preedit(), "👩🏽‍");
    assert_eq!(buffer.selections(), selections);
    assert!(matches!(buffer.save_ticket(), Err(BufferError::Composing)));
    assert_eq!(buffer.undo(0), Err(BufferError::Composing));
    buffer.commit_composition("👩🏽‍🚀").unwrap();
    assert_eq!(buffer.source(), "👩🏽‍🚀/👩🏽‍🚀");
    assert_eq!(buffer.revision(), 1);
    assert!(!buffer.composing());
    assert!(buffer.undo(1).unwrap());
    assert_eq!(buffer.source(), "one/two");
    assert_eq!(buffer.selections(), selections);
    assert!(!buffer.dirty());
    assert!(buffer.redo(2).unwrap());
    assert_eq!(buffer.source(), "👩🏽‍🚀/👩🏽‍🚀");
    assert_eq!(buffer.source_revision, FileRevision("ab".repeat(32)));
}
