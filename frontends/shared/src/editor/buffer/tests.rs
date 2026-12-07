use super::*;
use unicode_segmentation::UnicodeSegmentation;

fn buffer(text: &str) -> Buffer {
    Buffer::open(FileSnapshot {
        target: kanto_contracts::projects::editor::FileTarget {
            project_directory_id: "grant".into(),
            path: "file.rs".into(),
        },
        revision: FileRevision("ab".repeat(32)),
        content: text.into(),
    })
    .unwrap()
}
#[test]
fn emptiness_follows_current_text_through_an_edit_and_undo() {
    let mut b = buffer("");
    assert!(b.is_empty());

    b.insert(0, "λ").unwrap();
    assert!(!b.is_empty());
    assert_eq!(b.len(), "λ".len());

    assert!(b.undo(b.revision()).unwrap());
    assert!(b.is_empty());
}

#[test]
fn inspected_checkpoint_allows_a_revision_checked_save_without_losing_text_or_undo() {
    let mut b = buffer("original");
    b.insert(0, "local ").unwrap();
    let mut disk = b.saved_snapshot();
    disk.content = "external".into();
    disk.revision = FileRevision("cd".repeat(32));
    assert_eq!(
        b.adopt_checkpoint(0, &disk),
        Err(BufferError::StaleRevision)
    );
    b.adopt_checkpoint(b.revision(), &disk).unwrap();
    assert_eq!(b.source(), "local original");
    assert!(b.can_undo());
    let save = b.save_ticket().unwrap();
    assert_eq!(save.request.expected_revision, disk.revision);
    let mut saved = disk.clone();
    saved.content = save.request.content.clone();
    saved.revision = FileRevision("ef".repeat(32));
    assert!(b.acknowledge(&save, &saved));
    assert!(!b.dirty());
    b.undo(b.revision()).unwrap();
    assert_eq!(b.source(), "original");
    assert!(b.dirty());
    b.adopt_checkpoint(b.revision(), &disk).unwrap();
    b.discard(b.revision()).unwrap();
    assert_eq!(b.source(), "external");
    b.undo(b.revision()).unwrap();
    assert_eq!(b.source(), "original");
}

#[test]
fn unicode_boundaries_and_atomic_multicursor_undo() {
    let mut b = buffer("a日本🙂z");
    assert_eq!(
        b.select(vec![Selection::caret(2)]),
        Err(BufferError::InvalidSelection)
    );
    b.select(vec![Selection { anchor: 1, head: 7 }, Selection::caret(11)])
        .unwrap();
    b.insert(0, "λ").unwrap();
    assert_eq!(b.source(), "aλ🙂λz");
    assert_eq!(b.selections(), &[Selection::caret(3), Selection::caret(9)]);
    assert!(b.dirty());
    assert!(b.undo(1).unwrap());
    assert_eq!(b.source(), "a日本🙂z");
    assert_eq!(
        b.selections(),
        &[Selection { anchor: 1, head: 7 }, Selection::caret(11)]
    );
    assert!(!b.dirty());
    assert!(b.redo(2).unwrap());
    assert_eq!(b.source(), "aλ🙂λz");
    assert_eq!(b.insert(1, "late"), Err(BufferError::StaleRevision));
}
#[test]
fn identical_replacement_collapses_selection_without_dirtying_saved_source() {
    let mut b = buffer("x");
    b.select(vec![Selection { anchor: 0, head: 1 }]).unwrap();
    b.insert(0, "x").unwrap();
    assert_eq!(b.selections(), &[Selection::caret(1)]);
    assert!(!b.dirty());
    b.insert(1, "y").unwrap();
    assert_eq!(b.source(), "xy");
    b.undo(2).unwrap();
    b.undo(3).unwrap();
    assert_eq!(b.selections(), &[Selection { anchor: 0, head: 1 }]);
    assert_eq!(b.source(), "x");
}
#[test]
fn deleting_adjacent_selections_merges_converged_carets() {
    let mut b = buffer("ab");
    b.select(vec![
        Selection { anchor: 0, head: 1 },
        Selection { anchor: 1, head: 2 },
    ])
    .unwrap();
    b.insert(0, "").unwrap();
    assert_eq!(b.selections(), &[Selection::caret(0)]);
    b.insert(1, "λ").unwrap();
    assert_eq!(b.source(), "λ");
    b.undo(2).unwrap();
    b.undo(3).unwrap();
    assert_eq!(b.source(), "ab");
    assert_eq!(b.selections().len(), 2);
}
#[test]
fn overlapping_selection_or_oversize_is_atomic() {
    let mut b = buffer("abcd");
    assert_eq!(
        b.select(vec![Selection { anchor: 0, head: 3 }, Selection::caret(2)]),
        Err(BufferError::Overlap)
    );
    assert_eq!(
        b.insert(0, &"x".repeat(MAX_FILE_BYTES + 1)),
        Err(BufferError::TooLarge)
    );
    assert_eq!(b.source(), "abcd");
    assert_eq!(b.revision(), 0);
    assert!(!b.can_undo());
}
#[test]
fn composition_preedit_is_not_source_and_commits_once_with_undo() {
    let mut b = buffer("keep tail");
    b.select(vec![Selection { anchor: 0, head: 4 }]).unwrap();
    b.start_composition();
    b.update_composition("に".into());
    b.update_composition("日本".into());
    assert_eq!(b.source(), "keep tail");
    assert_eq!(b.insert(0, "late"), Err(BufferError::Composing));
    assert!(b.save_ticket().is_err());
    b.commit_composition("日本語").unwrap();
    b.commit_composition("日本語").unwrap();
    assert_eq!(b.source(), "日本語 tail");
    b.undo(1).unwrap();
    assert_eq!(b.source(), "keep tail");
    b.start_composition();
    b.commit_composition("").unwrap();
    assert_eq!(b.source(), "keep tail");
    assert_eq!(b.revision(), 2);
}
#[test]
fn save_ack_keeps_newer_edits_selection_and_history() {
    let mut b = buffer("a");
    b.select(vec![Selection::caret(1)]).unwrap();
    b.insert(0, "b").unwrap();
    let ticket = b.save_ticket().unwrap();
    b.insert(1, "c").unwrap();
    let file = FileSnapshot {
        target: b.target.clone(),
        revision: FileRevision("cd".repeat(32)),
        content: ticket.request.content.clone(),
    };
    assert!(b.acknowledge(&ticket, &file));
    assert_eq!(b.source(), "abc");
    assert_eq!(b.selections(), &[Selection::caret(3)]);
    assert!(b.dirty());
    b.undo(2).unwrap();
    assert_eq!(b.source(), "ab");
    assert!(!b.dirty());
    b.redo(3).unwrap();
    assert!(b.dirty());
    assert!(
        !b.acknowledge(&ticket, &file),
        "old source revision cannot ack again"
    );
}
#[test]
fn replace_all_and_new_edit_after_undo_do_not_replay_a_redo_branch() {
    let mut b = buffer("日本 x 日本");
    assert_eq!(b.replace_all(0, "日本", "λ").unwrap(), 2);
    assert_eq!(b.source(), "λ x λ");
    b.undo(1).unwrap();
    b.select(vec![Selection::caret(0)]).unwrap();
    b.insert(2, "new ").unwrap();
    assert!(!b.can_redo());
    assert_eq!(b.source(), "new 日本 x 日本");
    let mut many = buffer(&"x ".repeat(129));
    assert!(many.replace_all(0, "x", "z").is_err());
    assert_eq!(many.source(), "x ".repeat(129), "no partial Replace all");
}
#[test]
fn line_index_tracks_crlf_unicode_empty_and_piece_boundaries() {
    let mut b = buffer("日本\r\n🙂\n");
    assert_eq!(b.line_count(), 3);
    assert_eq!(b.slice(b.line_range(0)), "日本");
    assert_eq!(b.byte_at(0, 1), 3);
    assert_eq!(b.position(12), (1, 1));
    b.select(vec![Selection::caret(8)]).unwrap();
    b.delete(0, true).unwrap();
    assert_eq!(b.source(), "日本🙂\n");
    assert_eq!(b.line_count(), 2);
    b.undo(1).unwrap();
    assert_eq!(b.source(), "日本\r\n🙂\n");
    b.select(vec![Selection {
        anchor: 3,
        head: 12,
    }])
    .unwrap();
    b.insert(2, "α\nβ\n").unwrap();
    assert_eq!(b.source(), "日α\nβ\n\n");
    assert_eq!(b.line_count(), 4);
    assert_eq!(b.slice(b.line_range(1)), "β");
}
#[test]
fn deterministic_piece_edits_match_string_reference_and_line_positions() {
    let mut b = buffer("start\n日本🙂\r\nend\r");
    assert_eq!(b.slice(b.line_range(2)), "end\r");
    let mut reference = b.source();
    let mut seed = 47u64;
    for _ in 0..350 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let mut boundaries: Vec<_> = reference.char_indices().map(|(byte, _)| byte).collect();
        boundaries.push(reference.len());
        let a = boundaries[seed as usize % boundaries.len()];
        let z = boundaries[(seed >> 24) as usize % boundaries.len()];
        let range = a.min(z)..a.max(z);
        let replacement = ["", "λ", "🙂", "a\nb", "\r\n"][(seed >> 40) as usize % 5];
        b.select(vec![Selection {
            anchor: range.start,
            head: range.end,
        }])
        .unwrap();
        b.insert(b.revision(), replacement).unwrap();
        reference.replace_range(range, replacement);
        assert_eq!(b.source(), reference);
        assert_eq!(
            b.line_count(),
            reference.bytes().filter(|c| *c == b'\n').count() + 1
        );
        for (line, raw) in reference.split('\n').enumerate() {
            // Only a CR before LF is stripped, never a final literal CR.
            let expected = if line + 1 < b.line_count() {
                raw.strip_suffix('\r').unwrap_or(raw)
            } else {
                raw
            };
            assert_eq!(b.slice(b.line_range(line)), expected);
            for column in 0..=expected.chars().count() {
                let byte = b.byte_at(line, column);
                assert_eq!(b.position(byte), (line, column));
                assert!(reference.is_char_boundary(byte));
            }
        }
    }
}

fn clusters() -> &'static [&'static str] {
    &[
        "e\u{301}\u{308}",
        "\u{301}\u{308}",
        "👍🏽",
        "👩🏽‍🚀",
        "👨‍👩‍👧‍👦",
        "❤\u{fe0f}‍🔥",
        "1\u{fe0f}\u{20e3}",
        "🏴\u{e0067}\u{e0062}\u{e007f}",
        "🇺🇸",
        "\u{1100}\u{1161}\u{11a8}",
        "\u{915}\u{94d}\u{937}",
        "\u{600}a",
        "\u{915}\u{93e}",
        "\r\n",
        "\u{200d}",
        "\0",
    ]
}

#[test]
fn user_arrows_selection_extension_and_deletion_keep_extended_clusters_whole() {
    for cluster in clusters() {
        let source = format!("{cluster}x");
        let end = cluster.len();
        let mut b = buffer(&source);
        b.move_selection(Motion::Right, true).unwrap();
        assert_eq!(
            b.selections(),
            &[Selection {
                anchor: 0,
                head: end
            }],
            "{cluster:?}"
        );
        b.move_selection(Motion::Left, false).unwrap();
        assert_eq!(b.selections(), &[Selection::caret(0)]);
        b.move_selection(Motion::Right, false).unwrap();
        assert_eq!(b.selections(), &[Selection::caret(end)]);
        b.move_selection(Motion::Left, true).unwrap();
        let reverse = Selection {
            anchor: end,
            head: 0,
        };
        assert_eq!(b.selections(), &[reverse]);
        b.delete(0, false).unwrap();
        assert_eq!(b.source(), "x", "{cluster:?}");
        assert_eq!(b.selections(), &[Selection::caret(0)]);
        assert!(b.dirty());
        b.undo(1).unwrap();
        assert_eq!(b.source(), source);
        assert_eq!(
            b.selections(),
            &[reverse],
            "Undo retains selection direction"
        );
        assert!(!b.dirty());
        b.redo(2).unwrap();
        assert_eq!(b.source(), "x");

        for backward in [false, true] {
            let mut b = buffer(&source);
            b.select(vec![Selection::caret(if backward { end } else { 0 })])
                .unwrap();
            b.delete(0, backward).unwrap();
            assert_eq!(b.source(), "x", "{cluster:?}, backward={backward}");
            b.undo(1).unwrap();
            assert_eq!(b.source(), source);
        }
    }
}

#[test]
fn user_operations_snap_scalar_interior_without_rewriting_programmatic_selection() {
    let source = "e\u{301}\u{308}z";
    let end = "e\u{301}\u{308}".len();
    for byte in [1, 3] {
        for (motion, expected) in [(Motion::Left, 0), (Motion::Right, end)] {
            let mut b = buffer(source);
            b.select(vec![Selection::caret(byte)]).unwrap();
            assert_eq!(b.selections(), &[Selection::caret(byte)]);
            b.move_selection(motion, false).unwrap();
            assert_eq!(b.selections(), &[Selection::caret(expected)]);
            assert_eq!(b.revision(), 0);
            assert!(!b.dirty());
        }
        for backward in [false, true] {
            let mut b = buffer(source);
            b.select(vec![Selection::caret(byte)]).unwrap();
            b.delete(0, backward).unwrap();
            assert_eq!(b.source(), "z");
            b.undo(1).unwrap();
            assert_eq!(b.selections(), &[Selection::caret(byte)]);
        }
    }
    let mut b = buffer(source);
    b.select(vec![Selection::caret(1)]).unwrap();
    b.move_selection(Motion::Right, true).unwrap();
    assert_eq!(
        b.selections(),
        &[Selection {
            anchor: 0,
            head: end
        }]
    );
    b.select(vec![Selection::caret(3)]).unwrap();
    b.move_selection(Motion::Left, true).unwrap();
    assert_eq!(
        b.selections(),
        &[Selection {
            anchor: end,
            head: 0
        }]
    );
    let reverse = Selection { anchor: 3, head: 1 };
    b.select(vec![reverse]).unwrap();
    b.delete(0, false).unwrap();
    assert_eq!(b.source(), "z");
    b.undo(1).unwrap();
    assert_eq!(b.selections(), &[reverse]);
    b.move_selection(Motion::Left, false).unwrap();
    assert_eq!(b.selections(), &[Selection::caret(0)]);
    b.select(vec![reverse]).unwrap();
    b.move_selection(Motion::Right, false).unwrap();
    assert_eq!(b.selections(), &[Selection::caret(end)]);
}

#[test]
fn multiline_crlf_and_vertical_destinations_are_grapheme_edges() {
    let source = "ab\n👩🏽‍🚀x\r\ne\u{301}z\nq";
    let mut b = buffer(source);
    let emoji_start = b.line_range(1).start;
    let emoji_end = emoji_start + "👩🏽‍🚀".len();
    let combining_start = b.line_range(2).start;
    b.view.visible_lines = 2;
    // Scalar column one falls inside these clusters; user motion snaps left.
    b.select(vec![Selection::caret(1)]).unwrap();
    b.move_selection(Motion::Down, false).unwrap();
    assert_eq!(b.selections(), &[Selection::caret(emoji_start)]);
    b.move_selection(Motion::Right, false).unwrap();
    assert_eq!(b.selections(), &[Selection::caret(emoji_end)]);
    b.select(vec![Selection::caret(1)]).unwrap();
    b.move_selection(Motion::PageDown, true).unwrap();
    assert_eq!(
        b.selections(),
        &[Selection {
            anchor: 1,
            head: combining_start
        }]
    );
    b.select(vec![Selection::caret(b.byte_at(3, 1))]).unwrap();
    b.move_selection(Motion::Up, false).unwrap();
    assert_eq!(b.selections(), &[Selection::caret(combining_start)]);
    b.select(vec![Selection::caret(b.byte_at(3, 1))]).unwrap();
    b.move_selection(Motion::PageUp, false).unwrap();
    assert_eq!(b.selections(), &[Selection::caret(emoji_start)]);
    b.move_selection(Motion::End, false).unwrap();
    let crlf_start = b.line_range(1).end;
    assert_eq!(b.selections(), &[Selection::caret(crlf_start)]);
    b.move_selection(Motion::Right, true).unwrap();
    assert_eq!(
        b.selections(),
        &[Selection {
            anchor: crlf_start,
            head: combining_start
        }]
    );
    assert_eq!(b.slice(crlf_start..combining_start), "\r\n");
    b.move_selection(Motion::Left, false).unwrap();
    b.move_selection(Motion::Left, false).unwrap();
    assert_eq!(b.selections(), &[Selection::caret(emoji_end)]);
    b.move_selection(Motion::Home, false).unwrap();
    assert_eq!(b.selections(), &[Selection::caret(emoji_start)]);
    assert_eq!(b.revision(), 0);
    assert!(!b.dirty());

    for backward in [false, true] {
        b.select(vec![Selection::caret(
            crlf_start + usize::from(backward) * 2,
        )])
        .unwrap();
        let revision = b.revision();
        b.delete(revision, backward).unwrap();
        assert_eq!(b.source(), source.replacen("\r\n", "", 1));
        b.undo(b.revision()).unwrap();
        assert_eq!(b.source(), source);
    }
    // A scalar caret between CR and LF is still legitimate; user delete is atomic.
    b.select(vec![Selection::caret(crlf_start + 1)]).unwrap();
    b.delete(b.revision(), true).unwrap();
    assert_eq!(b.source(), source.replacen("\r\n", "", 1));
}

#[test]
fn grapheme_multicursor_delete_is_one_transaction_in_original_selection_order() {
    let source = "e\u{301}/👩🏽‍🚀/🇺🇸";
    let combining_end = "e\u{301}".len();
    let emoji_start = combining_end + 1;
    let emoji_end = emoji_start + "👩🏽‍🚀".len();
    for backward in [false, true] {
        let mut b = buffer(source);
        let selections = if backward {
            vec![
                Selection::caret(source.len()),
                Selection::caret(combining_end),
                Selection::caret(emoji_end),
            ]
        } else {
            vec![
                Selection::caret(emoji_end + 1),
                Selection::caret(0),
                Selection::caret(emoji_start),
            ]
        };
        b.select(selections.clone()).unwrap();
        b.delete(0, backward).unwrap();
        assert_eq!(b.source(), "//");
        assert_eq!(
            b.selections(),
            &[
                Selection::caret(2),
                Selection::caret(0),
                Selection::caret(1)
            ]
        );
        assert_eq!(b.revision(), 1);
        b.undo(1).unwrap();
        assert_eq!(b.source(), source);
        assert_eq!(b.selections(), selections);
        assert!(!b.dirty());
        b.redo(2).unwrap();
        assert_eq!(b.source(), "//");
        b.insert(3, "λ").unwrap();
        assert_eq!(b.source(), "λ/λ/λ");
    }
}

#[test]
fn grapheme_expansion_overlap_is_rejected_without_partial_edits_or_history() {
    let source = "e\u{301}\u{308}z";
    for selections in [
        vec![Selection::caret(1), Selection::caret(3)],
        vec![
            Selection { anchor: 1, head: 3 },
            Selection { anchor: 5, head: 3 },
        ],
    ] {
        let mut b = buffer(source);
        b.select(selections.clone()).unwrap();
        for backward in [false, true] {
            assert_eq!(b.delete(0, backward), Err(BufferError::Overlap));
            assert_eq!(b.source(), source);
            assert_eq!(b.selections(), selections);
            assert_eq!(b.revision(), 0);
            assert!(!b.can_undo());
            assert!(!b.can_redo());
            assert!(!b.dirty());
        }
    }
    let mut b = buffer(source);
    let selections = vec![
        Selection { anchor: 0, head: 1 },
        Selection { anchor: 3, head: 5 },
    ];
    b.select(selections.clone()).unwrap();
    assert_eq!(
        b.move_selection(Motion::Right, true),
        Err(BufferError::Overlap)
    );
    assert_eq!(
        b.selections(),
        selections,
        "overlapping extension is also atomic"
    );
    assert_eq!(b.source(), source);
    assert_eq!(b.revision(), 0);
    assert!(!b.can_undo());
    b.select(vec![Selection::caret(1), Selection::caret(3)])
        .unwrap();
    b.move_selection(Motion::Right, false).unwrap();
    assert_eq!(
        b.selections(),
        &[Selection::caret(5)],
        "converging user carets collapse once"
    );
    b.delete(0, true).unwrap();
    assert_eq!(b.source(), "z");
}

#[test]
fn programmatic_scalar_edits_find_and_checkpoint_do_not_force_grapheme_coordinates() {
    let mut b = buffer("e\u{301}\r\nz");
    let source_revision = b.source_revision.clone();
    b.select(vec![Selection::caret(1)]).unwrap();
    assert_eq!(b.byte_at(0, 1), 1);
    assert_eq!(b.position(1), (0, 1));
    b.insert(0, "x").unwrap();
    assert_eq!(b.source(), "ex\u{301}\r\nz");
    assert_eq!(
        b.selections(),
        &[Selection::caret(2)],
        "scalar post-edit byte, not snapped"
    );
    assert_eq!(b.source_revision, source_revision);
    let ticket = b.save_ticket().unwrap();
    b.replace_all(1, "\u{301}", "\u{308}").unwrap();
    assert_eq!(b.source(), "ex\u{308}\r\nz");
    assert!(b.find_next("\u{308}").unwrap());
    assert_eq!(b.selections(), &[Selection { anchor: 2, head: 4 }]);
    b.insert(2, "").unwrap();
    assert_eq!(b.source(), "ex\r\nz");
    b.select(vec![Selection::caret(3)]).unwrap(); // between CR and LF
    b.insert(3, "_").unwrap();
    assert_eq!(b.source(), "ex\r_\nz");
    let ack = FileSnapshot {
        target: b.target.clone(),
        revision: FileRevision("cd".repeat(32)),
        content: ticket.request.content.clone(),
    };
    assert!(b.acknowledge(&ticket, &ack));
    assert!(b.dirty());
    for expected in 4..7 {
        b.undo(expected).unwrap();
    }
    assert_eq!(b.source(), "ex\u{301}\r\nz");
    assert!(!b.dirty(), "Undo returns to the acknowledged checkpoint");
    b.undo(7).unwrap();
    assert_eq!(b.source(), "e\u{301}\r\nz");
    assert_eq!(b.selections(), &[Selection::caret(1)]);
    assert!(
        b.dirty(),
        "original source is older than the acknowledged checkpoint"
    );
}

fn assert_grapheme_model(text: &Text, source: &str) {
    let mut edges: Vec<_> = source
        .grapheme_indices(true)
        .map(|(byte, _)| byte)
        .collect();
    edges.push(source.len());
    for byte in source
        .char_indices()
        .map(|(byte, _)| byte)
        .chain(std::iter::once(source.len()))
    {
        let previous = edges
            .iter()
            .copied()
            .rev()
            .find(|edge| *edge < byte)
            .unwrap_or(0);
        let next = edges
            .iter()
            .copied()
            .find(|edge| *edge > byte)
            .unwrap_or(source.len());
        let floor = edges
            .iter()
            .copied()
            .rev()
            .find(|edge| *edge <= byte)
            .unwrap();
        let ceil = edges.iter().copied().find(|edge| *edge >= byte).unwrap();
        assert_eq!(
            text.previous(byte),
            previous,
            "previous at {byte} in {source:?}"
        );
        assert_eq!(text.next(byte), next, "next at {byte} in {source:?}");
        assert_eq!(
            text.grapheme_floor(byte),
            floor,
            "floor at {byte} in {source:?}"
        );
        assert_eq!(
            text.grapheme_ceil(byte),
            ceil,
            "ceil at {byte} in {source:?}"
        );
    }
}

#[test]
fn piece_seams_and_long_context_match_contiguous_extended_grapheme_model() {
    let cases = [
        String::new(),
        clusters().join("\n"),
        format!(
            "👩{}‍🚀\n{}\r\n{}a",
            "\u{301}".repeat(100),
            "🇺🇸🇨🇦🇯".repeat(24),
            "\u{600}".repeat(80)
        ),
        format!(
            "\u{915}{}\u{937}\n\u{1100}\u{1161}\u{11a8}\0e\u{301}\u{2028}z",
            "\u{94d}\u{200d}".repeat(48)
        ),
    ];
    for source in cases {
        assert_grapheme_model(&Text::new(source.clone()), &source);
        // Every scalar is a distinct allocation, including CR|LF and every
        // emoji/ZWJ/Indic/RI seam. No real file/provider fixtures are involved.
        let mut pieces = Text::new(String::new());
        for scalar in source.chars() {
            let mut encoded = [0; 4];
            let end = pieces.len();
            pieces.replace_ranges(std::iter::once(end..end), scalar.encode_utf8(&mut encoded));
        }
        assert_eq!(pieces.source(), source);
        assert_grapheme_model(&pieces, &source);
    }
}

#[test]
fn synthetic_piece_edits_and_user_deletions_match_string_grapheme_model() {
    let mut b = buffer("e\u{301}\r\n👩🏽‍🚀🇺🇸z");
    let mut source = b.source();
    let mut seed = 53u64;
    for _ in 0..120 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let scalars: Vec<_> = source
            .char_indices()
            .map(|(byte, _)| byte)
            .chain(std::iter::once(source.len()))
            .collect();
        let a = scalars[seed as usize % scalars.len()];
        let z = scalars[(seed >> 24) as usize % scalars.len()];
        let range = a.min(z)..a.max(z);
        let inserted = [
            "",
            "\u{301}",
            "👩🏽‍🚀",
            "🇺🇸🇯",
            "\r\n",
            "\u{915}\u{94d}\u{937}",
            "x",
        ][(seed >> 40) as usize % 7];
        b.select(vec![Selection {
            anchor: range.end,
            head: range.start,
        }])
        .unwrap();
        b.insert(b.revision(), inserted).unwrap();
        source.replace_range(range, inserted);
        assert_eq!(b.source(), source);
        assert_grapheme_model(&b.current.text, &source);
        let scalars: Vec<_> = source
            .char_indices()
            .map(|(byte, _)| byte)
            .chain(std::iter::once(source.len()))
            .collect();
        let caret = scalars[(seed >> 16) as usize % scalars.len()];
        let mut edges: Vec<_> = source
            .grapheme_indices(true)
            .map(|(byte, _)| byte)
            .collect();
        edges.push(source.len());
        for backward in [false, true] {
            let start = edges
                .iter()
                .copied()
                .rev()
                .find(|edge| {
                    if backward {
                        *edge < caret
                    } else {
                        *edge <= caret
                    }
                })
                .unwrap_or(0);
            let end = edges
                .iter()
                .copied()
                .find(|edge| {
                    if backward {
                        *edge >= caret
                    } else {
                        *edge > caret
                    }
                })
                .unwrap_or(source.len());
            let mut edited = b.clone();
            edited.select(vec![Selection::caret(caret)]).unwrap();
            edited.delete(edited.revision(), backward).unwrap();
            let mut expected = source.clone();
            expected.replace_range(start..end, "");
            assert_eq!(edited.source(), expected);
            if start != end {
                edited.undo(edited.revision()).unwrap();
                assert_eq!(edited.source(), source);
                assert_eq!(edited.selections(), &[Selection::caret(caret)]);
            }
        }
    }
}

#[test]
fn saved_snapshot_advances_only_on_matching_ack_and_never_changes_live_buffer() {
    let mut b = buffer("e\u{301}界\r\n");
    let original = b.saved_snapshot();
    b.insert(0, "first\r\n").unwrap();
    let ticket = b.save_ticket().unwrap();
    b.insert(b.revision(), "newer").unwrap();
    let current = b.source();
    assert_eq!(
        b.saved_snapshot(),
        original,
        "a save intent/unknown acknowledgement is not a saved fact"
    );
    let acknowledged = FileSnapshot {
        target: b.target.clone(),
        revision: FileRevision("cc".repeat(32)),
        content: ticket.request.content.clone(),
    };
    assert!(b.acknowledge(&ticket, &acknowledged));
    assert_eq!(b.saved_snapshot(), acknowledged);
    assert_eq!(b.source(), current);
    assert!(b.dirty());
    b.undo(b.revision()).unwrap();
    assert_eq!(b.source(), ticket.request.content);
    assert_eq!(b.saved_snapshot(), acknowledged);
    assert!(!b.dirty());
}

#[test]
fn empty_and_document_edges_remain_noop_without_undo_or_dirty_state() {
    for source in ["", "e\u{301}\r\n"] {
        let mut b = buffer(source);
        b.move_selection(Motion::Left, false).unwrap();
        b.delete(0, true).unwrap();
        assert_eq!(b.selections(), &[Selection::caret(0)]);
        b.select(vec![Selection::caret(source.len())]).unwrap();
        b.move_selection(Motion::Right, false).unwrap();
        b.delete(0, false).unwrap();
        assert_eq!(b.selections(), &[Selection::caret(source.len())]);
        assert_eq!(b.source(), source);
        assert_eq!(b.revision(), 0);
        assert!(!b.dirty());
        assert!(!b.can_undo());
    }
}
