//! Deterministic original motion-owner regressions; no renderer clocks/timers.
//! Physical CSS frames, native activation, IME and Undo remain acceptance gates.
use super::*;

fn near(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-10, "{actual} != {expected}");
}

#[test]
fn repeated_reversal_matches_native_shortening_without_restarting_the_surface() {
    let mut motion = Motion::new(false, 320.0);
    motion.sync(true, 320.0, 1000.0, false);
    near(motion.progress.at(1075.0), 7.0 / 8.0);
    motion.sync(false, 320.0, 1075.0, false);
    near(motion.progress.at(1075.0), 7.0 / 8.0);
    near(motion.progress.shortening, 7.0 / 8.0);
    // Half of the shortened closing duration, not half of a new150ms.
    let reopen = 1075.0 + 150.0 * 7.0 / 16.0;
    near(motion.progress.at(reopen), 7.0 / 64.0);
    motion.sync(true, 320.0, reopen, false);
    near(motion.progress.at(reopen), 7.0 / 64.0);
    near(motion.progress.shortening, 57.0 / 64.0);
    near(
        motion.progress.at(reopen + 150.0 * 57.0 / 128.0),
        455.0 / 512.0,
    );
    near(motion.progress.at(reopen + 150.0 * 57.0 / 64.0), 1.0);
    assert_eq!(motion.progress.duration, 150.0);
}

#[test]
fn reopening_after_a_complete_close_uses_the_original_full_timeline() {
    let mut motion = Motion::new(true, 304.2);
    motion.sync(false, 304.2, 1000.0, false);
    assert_eq!(motion.progress.at(1150.0), 0.0);
    motion.sync(true, 304.2, 1150.0, false);
    assert_eq!(motion.progress.shortening, 1.0);
    assert_eq!(motion.progress.at(1225.0), 0.875);
    assert_eq!(motion.progress.at(1300.0), 1.0);
}

#[test]
fn a_pointer_claim_during_reversed_close_starts_from_the_native_position() {
    let mut motion = Motion::new(false, 320.0);
    motion.sync(true, 320.0, 1000.0, false);
    motion.sync(false, 320.0, 1075.0, false);
    let claim = 1075.0 + 150.0 * 7.0 / 16.0;
    motion.down(8, 40.0, 300.0, claim - 1.0);
    assert!(motion.moved(8, 56.0, 300.0, claim));
    near(motion.progress.to, 7.0 / 64.0 + 16.0 / 320.0);
    assert_eq!(motion.width.to, 320.0);
    assert_eq!(motion.up(8, 56.0, 300.0, claim + 200.0, false), Some(false));
    assert_eq!(motion.up(8, 56.0, 300.0, claim + 201.0, false), None);
    assert_eq!(motion.progress.at(claim + 350.0), 0.0);
}

#[test]
fn unchanged_layout_props_do_not_restart_an_interrupted_timeline() {
    let mut motion = Motion::new(false, 320.0);
    motion.sync(true, 320.0, 1000.0, false);
    motion.sync(false, 320.0, 1075.0, false);
    let before = motion.progress;
    for time in [1076.0, 1100.0, 1150.0] {
        motion.sync(false, 320.0, time, false);
        assert_eq!(motion.progress.began, before.began);
        assert_eq!(motion.progress.shortening, before.shortening);
        assert_eq!(motion.progress.from, before.from);
    }
    assert_eq!(motion.progress.at(1206.25), 0.0);
}

#[test]
fn reduced_motion_wins_midflight_even_when_open_and_width_are_unchanged() {
    let mut motion = Motion::new(false, 304.2);
    motion.sync(true, 390.0, 1000.0, false);
    assert!(motion.progress.at(1035.0) < 1.0);
    assert!(motion.width.at(1035.0) < 390.0);
    motion.sync(true, 390.0, 1035.0, true);
    assert_eq!(motion.progress.at(1035.0), 1.0);
    assert_eq!(motion.width.at(1035.0), 390.0);
    motion.down(1, 300.0, 300.0, 1036.0);
    assert_eq!(motion.gesture.as_ref().unwrap().base, 1.0);
    assert!(motion.moved(1, 280.0, 300.0, 1037.0));
    near(motion.progress.to, 1.0 - 20.0 / 390.0);
    motion.cancel(1038.0, true);
    assert_eq!(motion.progress.at(1038.0), 1.0);
    motion.sync(true, 390.0, 1040.0, false);
    assert_eq!(
        motion.progress.at(1040.0),
        1.0,
        "turning motion back on cannot replay the exit"
    );
}

#[test]
fn reduced_retarget_to_the_same_destination_also_cancels_the_old_sample() {
    let mut tween = Tween::still(0.0, 150.0);
    tween.retarget(1.0, 1000.0, false);
    tween.retarget(1.0, 1035.0, true);
    assert_eq!(tween.at(1035.0), 1.0);
    assert_eq!(tween.from, tween.to);
    assert_eq!(tween.shortening, 1.0);
    tween.retarget(0.0, 1040.0, false);
    tween.retarget(1.0, 1040.0, false);
    assert_eq!(
        tween.at(1040.0),
        1.0,
        "zero-distance reversal must stay finite"
    );
}

#[test]
fn shared_sheet_keeps_280ms_and_uses_the_same_reversal_and_motion_policy() {
    let mut motion = Motion::sheet(false, 378.0);
    motion.sync(true, 378.0, 1000.0, false);
    near(motion.progress.at(1140.0), 7.0 / 8.0);
    motion.sync(false, 378.0, 1140.0, false);
    near(motion.progress.at(1262.5), 7.0 / 64.0);
    assert_eq!(motion.progress.duration, 280.0);
    motion.sync(false, 378.0, 1262.5, true);
    assert_eq!(motion.progress.at(1262.5), 0.0);
    motion.sync(true, 378.0, 1300.0, false);
    assert_eq!(motion.progress.at(1440.0), 0.875);
    assert_eq!(motion.progress.at(1580.0), 1.0);
}

#[test]
fn search_width_reversal_and_new_destinations_keep_native_width_sampling() {
    let mut motion = Motion::new(true, 304.2);
    motion.sync(true, 390.0, 1000.0, false);
    let half = 304.2 + (390.0 - 304.2) * 0.875;
    near(motion.width.at(1075.0), half);
    motion.sync(true, 304.2, 1075.0, false);
    near(motion.width.at(1075.0), half);
    near(motion.width.shortening, 0.875);
    near(motion.width.at(1206.25), 304.2);
    // Rotation is a new destination, not another open/close reversal.
    motion.sync(true, 480.0, 1100.0, false);
    assert_eq!(motion.width.shortening, 1.0);
    assert_eq!(motion.width.at(1250.0), 480.0);
}
