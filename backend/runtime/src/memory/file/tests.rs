use super::*;
use crate::storage::db::test_support::TestDirectory;

fn scratch() -> (TestDirectory, PathBuf) {
    let root = TestDirectory::new();
    let file = path(&root, "user-1").unwrap();
    (root, file)
}

#[test]
fn edits_check_authority_with_the_lock_held_and_the_replacement_staged() {
    let (_root, file) = scratch();
    save(&file, "original", || Ok(())).unwrap();
    for (operation, staged) in [
        ("save", "- original\n- new\n"),
        ("update", "- new\n"),
        ("forget", ""),
    ] {
        let calls = std::cell::Cell::new(0);
        let check = || {
            calls.set(calls.get() + 1);
            assert!(matches!(
                EDIT_LOCK.try_lock(),
                Err(std::sync::TryLockError::WouldBlock)
            ));
            assert_eq!(read(&file).unwrap(), "- original\n");
            if calls.get() == 1 {
                assert_eq!(
                    std::fs::read_dir(file.parent().unwrap()).unwrap().count(),
                    1
                );
                return Ok(());
            }
            let temporary = std::fs::read_dir(file.parent().unwrap())
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .find(|path| path != &file)
                .expect("replacement staged before the caller check");
            assert_eq!(std::fs::read_to_string(temporary).unwrap(), staged);
            anyhow::bail!("revoked");
        };
        let result = match operation {
            "save" => save(&file, "new", check),
            "update" => update(&file, "original", "new", check),
            "forget" => forget(&file, "original", check),
            _ => unreachable!("known file operation"),
        };
        assert_eq!(result.unwrap_err().to_string(), "revoked");
        assert_eq!(calls.get(), 2);
        assert_eq!(read(&file).unwrap(), "- original\n");
        assert_eq!(
            std::fs::read_dir(file.parent().unwrap()).unwrap().count(),
            1
        );
    }
}

#[test]
fn save_creates_the_file_and_appends_bullet_lines() {
    let (_root, file) = scratch();
    assert_eq!(read(&file).unwrap(), "");
    save(&file, "Prefers tabs over spaces", || Ok(())).unwrap();
    save(&file, "- Lives in Oslo\n", || Ok(())).unwrap();
    assert_eq!(
        read(&file).unwrap(),
        "- Prefers tabs over spaces\n- Lives in Oslo\n"
    );
}

#[test]
fn growing_edits_respect_the_editor_limit_but_oversized_files_can_shrink() {
    let (_root, file) = scratch();
    let boundary = format!("{}\n- unique\n", "x".repeat(MAX_FILE_BYTES - 10));
    assert_eq!(boundary.len(), MAX_FILE_BYTES);
    write_atomically(&file, &boundary, || Ok(())).unwrap();
    assert!(save(&file, "overflow", || Ok(())).is_err());
    assert!(update(&file, "unique", "longer unique", || Ok(())).is_err());
    assert_eq!(read(&file).unwrap(), boundary);

    let oversized = format!("{boundary}- extra\n");
    std::fs::write(&file, &oversized).unwrap();
    update(&file, "unique", "short", || Ok(())).unwrap();
    assert_eq!(
        read(&file).unwrap(),
        oversized.replacen("unique", "short", 1)
    );
    forget(&file, "extra", || Ok(())).unwrap();
    assert!(read(&file).unwrap().len() < MAX_FILE_BYTES);
}

#[test]
fn save_rejects_empty_and_multi_line_text() {
    let (_root, file) = scratch();
    assert!(save(&file, "   ", || Ok(())).is_err());
    assert!(save(&file, "one\ntwo", || Ok(())).is_err());
    assert!(save(&file, "tab\there\0", || Ok(())).is_err());
    assert!(!file.exists(), "a rejected save must not create the file");
}

#[test]
fn update_replaces_the_one_exact_occurrence() {
    let (_root, file) = scratch();
    save(&file, "Lives in Oslo", || Ok(())).unwrap();
    save(&file, "Works on Kanto", || Ok(())).unwrap();
    update(&file, "Oslo", "Bergen", || Ok(())).unwrap();
    assert_eq!(
        read(&file).unwrap(),
        "- Lives in Bergen\n- Works on Kanto\n"
    );
}

#[test]
fn update_fails_without_writing_when_text_is_missing_or_repeated() {
    let (_root, file) = scratch();
    save(&file, "Drinks tea", || Ok(())).unwrap();
    save(&file, "Brews tea at four", || Ok(())).unwrap();
    let before = read(&file).unwrap();
    let missing = update(&file, "coffee", "espresso", || Ok(()))
        .unwrap_err()
        .to_string();
    assert!(missing.contains("No memory line contains that exact text"));
    let repeated = update(&file, "tea", "coffee", || Ok(()))
        .unwrap_err()
        .to_string();
    assert!(repeated.contains("appears 2 times"));
    assert_eq!(read(&file).unwrap(), before);
}

#[test]
fn forget_removes_the_one_line_that_contains_the_text() {
    let (_root, file) = scratch();
    save(&file, "Owns a bicycle", || Ok(())).unwrap();
    save(&file, "Prefers dark mode", || Ok(())).unwrap();
    forget(&file, "bicycle", || Ok(())).unwrap();
    assert_eq!(read(&file).unwrap(), "- Prefers dark mode\n");
}

#[test]
fn forget_fails_without_writing_when_no_line_or_several_lines_match() {
    let (_root, file) = scratch();
    save(&file, "Drinks tea", || Ok(())).unwrap();
    save(&file, "Brews tea at four", || Ok(())).unwrap();
    let before = read(&file).unwrap();
    let missing = forget(&file, "coffee", || Ok(())).unwrap_err().to_string();
    assert!(missing.contains("No memory line contains that exact text"));
    let ambiguous = forget(&file, "tea", || Ok(())).unwrap_err().to_string();
    assert!(ambiguous.contains("appears 2 times"));
    assert_eq!(read(&file).unwrap(), before);
}

#[test]
fn folder_prompt_shares_one_budget_across_note_files() {
    let (root, global) = scratch();
    let project = project_path(&root, 7);
    let global_note = "- Global note in 日本語\n";
    let project_note = "- Project note in 日本語\n";
    for (file, text) in [(&global, global_note), (&project, project_note)] {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text.repeat(220)).unwrap();
    }
    let global_heading = format!("Memory folder: {}\n", global.parent().unwrap().display());
    let project_heading = format!("Memory folder: {}\n", project.parent().unwrap().display());
    let body = prompt(&[global, project]);

    assert!(
        body.len() <= 8_000,
        "folder context used {} bytes",
        body.len()
    );
    assert!(body.starts_with(&format!("{global_heading}{global_note}")));
    assert!(body.contains(&format!("{project_heading}{project_note}")));
    assert!(body.contains(OVER_BUDGET_NOTICE));
}

#[test]
fn prompt_body_gives_the_whole_file_when_it_fits_and_cuts_whole_lines_otherwise() {
    assert_eq!(prompt_body("   \n", 1_000), None);
    assert_eq!(
        prompt_body("- a\n- b\n", 1_000).as_deref(),
        Some("- a\n- b\n")
    );
    let long = (1..=40)
        .map(|index| format!("- fact number {index}\n"))
        .collect::<String>();
    let room = 300;
    let body = prompt_body(&long, room).unwrap();
    assert!(
        body.ends_with(OVER_BUDGET_NOTICE),
        "the notice closes an over-budget prompt"
    );
    assert!(body.contains("tighten") || body.contains("Tighten"));
    let kept = body.strip_suffix(OVER_BUDGET_NOTICE).unwrap();
    assert!(kept.ends_with('\n'), "only whole lines are kept");
    assert!(kept.len() + OVER_BUDGET_NOTICE.len() <= room);
    assert!(long.starts_with(kept));
}

#[test]
fn prompt_read_is_bounded_and_keeps_utf8_and_truncation_notice() {
    let (_root, file) = scratch();
    save(&file, "日本語", || Ok(())).unwrap();
    std::fs::write(&file, "日本語".repeat(MAX_FILE_BYTES)).unwrap();
    let room = 301;
    let text = read_for_prompt(&file, room).unwrap();
    assert!(text.len() <= room + 4);
    assert!(text.len() > room);
    assert!(prompt_body(&text, room)
        .unwrap()
        .ends_with(OVER_BUDGET_NOTICE));
}

#[test]
fn prompt_body_cut_respects_utf8_boundaries() {
    let text = "- 日本語のメモ\n".repeat(20);
    // Seven prefix bytes would split 本 (bytes 5..8).
    let room = OVER_BUDGET_NOTICE.len() + 7;
    let body = prompt_body(&text, room).unwrap();
    assert_eq!(body, format!("- 日{OVER_BUDGET_NOTICE}"));
    assert_eq!(body.len(), room - 2);
    assert!(body.len() <= room);
}

#[test]
fn path_is_one_folder_per_user_and_rejects_traversal() {
    let data = Path::new("/data/kanto");
    assert_eq!(
        path(data, "3f2c-user_1").unwrap(),
        data.join("memory").join("3f2c-user_1").join(FILE_NAME)
    );
    assert!(path(data, "../other").is_err());
    assert!(path(data, "a/b").is_err());
    assert!(path(data, "").is_err());
}

#[test]
fn writes_leave_only_the_memory_file_in_its_folder() {
    let (_root, file) = scratch();
    save(&file, "Drinks tea", || Ok(())).unwrap();
    update(&file, "tea", "coffee", || Ok(())).unwrap();
    forget(&file, "coffee", || Ok(())).unwrap();
    let names = std::fs::read_dir(file.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert_eq!(names, vec![FILE_NAME.to_owned()]);
}

#[test]
fn prompt_body_keeps_the_start_of_an_overlong_first_line() {
    let line = "x".repeat(500);
    let body = prompt_body(&line, 300).unwrap();
    let kept = body
        .strip_suffix(OVER_BUDGET_NOTICE)
        .expect("the notice closes an over-budget prompt");
    assert!(
        !kept.is_empty(),
        "the start of the line still reaches the prompt"
    );
    assert!(line.starts_with(kept));
    assert!(kept.len() + OVER_BUDGET_NOTICE.len() <= 300);
}

#[test]
fn forget_refuses_text_that_repeats_within_one_line() {
    let (_root, file) = scratch();
    save(&file, "Drinks tea and tea", || Ok(())).unwrap();
    let before = read(&file).unwrap();
    let refused = forget(&file, "tea", || Ok(())).unwrap_err().to_string();
    assert!(refused.contains("appears 2 times"));
    assert_eq!(read(&file).unwrap(), before);
}
