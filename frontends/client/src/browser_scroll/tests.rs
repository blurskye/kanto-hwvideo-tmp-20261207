use super::*;

const W: u32 = 800;
const ROWS: u32 = 600;
const MARGIN: u32 = 120;

fn page(y: f64) -> BrowserPageScroll {
    BrowserPageScroll {
        x: 0.,
        y,
        to_x: 0.,
        to_y: y,
        min_x: 0.,
        min_y: 0.,
        max_x: 0.,
        max_y: 2000.,
        snap: false,
        locked_x: false,
        locked_y: false,
    }
}

fn scroll(page: BrowserPageScroll) -> Option<BrowserVideoScroll> {
    Some(BrowserVideoScroll {
        above: MARGIN,
        below: MARGIN,
        overscan: true,
        page: Some(page),
    })
}

fn verdict() -> BrowserWheelVerdict {
    BrowserWheelVerdict {
        x: 0.5,
        y: 0.5,
        down: true,
        up: true,
        right: false,
        left: false,
        cancelable: false,
        run: BrowserWheelRun::None,
        notch_x: 0.,
        notch_y: 60.,
        predictable: true,
        fixed: Vec::new(),
        sticky: Vec::new(),
    }
}

fn show(scrolling: &mut Scrolling, at: BrowserPageScroll) {
    scrolling.picture(scroll(at), W, ROWS + 2 * MARGIN);
}

fn ready(at: f64) -> Scrolling {
    let mut scrolling = Scrolling::default();
    show(&mut scrolling, page(at));
    scrolling.verdict(verdict(), 0.);
    scrolling
}

fn notch(scrolling: &mut Scrolling, notches: f64, now: f64) -> bool {
    scrolling.wheel(0.5, 0.5, 0., notches * NOTCH_PIXELS, true, now)
}

#[test]
fn the_spline_matches_gecko_at_its_ends_and_rises() {
    let spline = Spline::new(0.25, 0.1, 0.6, 1.);
    assert_eq!(spline.value(0.), 0.);
    assert_eq!(spline.value(1.), 1.);
    let mut last = 0.;
    for step in 1..=100 {
        let value = spline.value(f64::from(step) / 100.);
        assert!(value >= last);
        last = value;
    }
    // Linear when both control points sit on the diagonal.
    assert_eq!(Spline::new(0.3, 0.3, 0.7, 0.7).value(0.42), 0.42);
}

#[test]
fn notch_glides_last_as_long_as_geckos() {
    let mut glide = Glide::new(0., 0.);
    glide.update(0., 100., 0.);
    // A first notch: three imaginary 100 ms intervals make the longest glide.
    assert_eq!(glide.length, 200.);
    assert_eq!(glide.position_at(200.5), 100.);
    // A notch 30 ms later: (30 + 200) / 3 = 76 ms, twice that.
    glide.update(30., 200., 0.);
    assert_eq!(glide.length, 152.);
    let mid = glide.position_at(100.);
    assert!(mid > 0. && mid < 200.);
    assert!(glide.velocity_at(100.) > 0.);
}

#[test]
fn a_notch_moves_the_picture_at_once_and_never_backward() {
    let mut scrolling = ready(0.);
    assert!(notch(&mut scrolling, 1., 0.));
    assert!(scrolling.active());
    let mut last = 0.;
    for now in [8., 16., 40., 60.] {
        let offset = scrolling.view(now).offset;
        assert!(offset >= last, "moved back at {now}: {offset} < {last}");
        last = offset;
    }
    assert!(last > 0.);
    // A real picture behind the prediction keeps what is on screen.
    let shown = last;
    show(&mut scrolling, page(10.));
    assert!((10. + scrolling.view(60.).offset - shown).abs() < 1e-9);
    // One ahead of it takes over.
    show(&mut scrolling, page(55.));
    assert_eq!(scrolling.view(61.).offset, 0.);
    // The page reaches the target: the run ends with nothing moved.
    show(&mut scrolling, page(60.));
    assert_eq!(scrolling.view(300.), View::default());
    assert!(!scrolling.active());
}

#[test]
fn notches_add_to_the_destination_and_stop_at_the_end_of_the_page() {
    let mut scrolling = ready(1950.);
    assert!(notch(&mut scrolling, 1., 0.));
    assert_eq!(scrolling.run.as_ref().unwrap().target, 2000.);
    // At the end already: nothing to predict.
    let mut at_end = ready(2000.);
    assert!(!notch(&mut at_end, 1., 0.));
    let mut scrolling = ready(0.);
    assert!(notch(&mut scrolling, 1., 0.));
    assert!(notch(&mut scrolling, 2., 30.));
    assert_eq!(scrolling.run.as_ref().unwrap().target, 180.);
}

#[test]
fn the_picture_never_moves_past_the_rows_painted_around_it() {
    let mut scrolling = ready(0.);
    for at in 0..10 {
        notch(&mut scrolling, 1., f64::from(at) * 5.);
    }
    assert_eq!(scrolling.view(400.).offset, f64::from(MARGIN));
}

#[test]
fn a_prediction_no_picture_reaches_eases_back_and_ends() {
    let mut scrolling = ready(0.);
    assert!(notch(&mut scrolling, 1., 0.));
    assert_eq!(scrolling.view(300.).offset, 60.);
    let easing = scrolling.view(300. + LATE_MS).offset;
    assert!(easing > 0. && easing <= 60.);
    assert!(scrolling.view(300. + LATE_MS + BLEND_MS / 2.).offset < easing);
    assert_eq!(
        scrolling.view(300. + LATE_MS + BLEND_MS + 1.),
        View::default()
    );
    assert!(!scrolling.active());
}

#[test]
fn in_doubt_it_only_forwards() {
    fn check(change: impl Fn(&mut Scrolling)) -> bool {
        let mut scrolling = ready(100.);
        change(&mut scrolling);
        notch(&mut scrolling, 1., 0.)
    }
    fn answer(change: fn(&mut BrowserWheelVerdict)) -> impl Fn(&mut Scrolling) {
        move |scrolling: &mut Scrolling| {
            let mut verdict = verdict();
            change(&mut verdict);
            scrolling.verdict(verdict, 0.);
        }
    }
    fn at(change: fn(&mut BrowserPageScroll)) -> impl Fn(&mut Scrolling) {
        move |scrolling: &mut Scrolling| {
            let mut at = page(100.);
            change(&mut at);
            show(scrolling, at);
        }
    }
    assert!(check(|_| {}));
    // The page may cancel wheels there and no run says it did not.
    assert!(!check(answer(|v| v.cancelable = true)));
    // A wheel there does not scroll the page this way.
    assert!(!check(answer(|v| v.down = false)));
    assert!(!check(answer(|v| v.predictable = false)));
    assert!(!check(answer(|v| v.notch_y = 0.)));
    // The answer was for another spot.
    assert!(!check(answer(|v| v.y = 0.2)));
    assert!(!check(at(|p| p.snap = true)));
    assert!(!check(at(|p| p.locked_y = true)));
    // The page is gliding the other way.
    assert!(!check(at(|p| p.to_y = 40.)));
    // No rows past the viewport, or no exact position.
    assert!(!check(|s| s.picture(
        Some(BrowserVideoScroll {
            above: 0,
            below: 0,
            overscan: false,
            page: Some(page(100.)),
        }),
        W,
        ROWS
    )));
    assert!(!check(|s| s.picture(None, W, ROWS)));
    // Touchpad pans and sideways wheels are never predicted.
    let mut scrolling = ready(100.);
    assert!(!scrolling.wheel(0.5, 0.5, 0., 30., false, 0.));
    assert!(!scrolling.wheel(0.5, 0.5, 57., 0., true, 0.));
}

#[test]
fn a_cancelable_spot_predicts_only_inside_a_run_the_page_let_through() {
    let mut scrolling = ready(100.);
    let mut answer = verdict();
    answer.cancelable = true;
    scrolling.verdict(answer.clone(), 0.);
    // The first wheel waits for the page.
    assert!(!notch(&mut scrolling, 1., 0.));
    answer.run = BrowserWheelRun::Other;
    scrolling.verdict(answer.clone(), 0.);
    assert!(!notch(&mut scrolling, 1., 50.));
    answer.run = BrowserWheelRun::Page;
    scrolling.verdict(answer, 0.);
    assert!(notch(&mut scrolling, 1., 100.));
    // After a pointer move, or once the run is stale, the page decides again.
    scrolling.pointer_moved();
    assert!(!notch(&mut scrolling, 1., 150.));
    assert!(!notch(&mut scrolling, 1., 150. + RUN_TRUST_MS + 1.));
}

#[test]
fn boxes_that_stay_put_are_kept_only_where_they_cannot_show_twice() {
    let header = BrowserBox {
        x: 0,
        y: 0,
        width: W,
        height: 60,
    };
    let footer = BrowserBox {
        y: ROWS as i32 - 40,
        height: 40,
        ..header
    };
    let with = |fixed: Vec<BrowserBox>, sticky: Vec<BrowserBox>| {
        let mut scrolling = ready(100.);
        let mut answer = verdict();
        answer.fixed = fixed;
        answer.sticky = sticky;
        scrolling.verdict(answer, 0.);
        scrolling
    };
    let mut scrolling = with(vec![header], Vec::new());
    assert!(notch(&mut scrolling, 1., 0.));
    assert_eq!(scrolling.view(50.).still, vec![header]);
    // Moving up, a top header would leave a copy of itself under it.
    assert!(!notch(&mut with(vec![header], Vec::new()), -1., 0.));
    // Moving down, a footer would.
    assert!(!notch(&mut with(vec![footer], Vec::new()), 1., 0.));
    assert!(notch(&mut with(vec![footer], Vec::new()), -1., 0.));
    // A sticky box in the flow that the move brings to the top could stick there.
    let flowing = BrowserBox { y: 30, ..header };
    assert!(!notch(&mut with(Vec::new(), vec![flowing]), 1., 0.));
    // Boxes covering most of the page.
    let cover = BrowserBox {
        height: ROWS,
        ..header
    };
    assert!(!notch(&mut with(vec![cover], Vec::new()), 1., 0.));
    // In layers a fixed box is a surface of its own: it never moves, wherever it is.
    let layered = |fixed: Vec<BrowserBox>, sticky: Vec<BrowserBox>| {
        let mut scrolling = with(fixed, sticky);
        scrolling.layers(true);
        show(&mut scrolling, page(100.));
        scrolling
    };
    let mut scrolling = layered(vec![footer, cover], Vec::new());
    assert!(notch(&mut scrolling, 1., 0.));
    assert!(scrolling.view(50.).still.is_empty());
    assert!(!notch(&mut layered(Vec::new(), vec![flowing]), 1., 0.));
}

#[test]
fn a_wheel_it_does_not_predict_hands_back_to_the_real_picture() {
    let mut scrolling = ready(100.);
    assert!(notch(&mut scrolling, 1., 0.));
    let before = scrolling.view(50.).offset;
    assert!(before > 0.);
    // The other way: the prediction eases out instead of guessing.
    assert!(!notch(&mut scrolling, -1., 60.));
    assert!(scrolling.view(60.).offset <= before);
    assert_eq!(scrolling.view(60. + BLEND_MS + 1.), View::default());
    assert!(!scrolling.active());
}

#[test]
fn a_notch_past_the_end_of_the_page_keeps_the_run_going_there() {
    let mut scrolling = ready(1900.);
    assert!(notch(&mut scrolling, 1., 0.));
    assert!(notch(&mut scrolling, 1., 20.));
    let before = scrolling.view(40.).offset;
    // Nothing left to add, and nothing eases back.
    assert!(notch(&mut scrolling, 1., 40.));
    assert_eq!(scrolling.run.as_ref().unwrap().target, 2000.);
    assert!(scrolling.view(41.).offset >= before);
}

#[test]
fn a_wheel_the_same_way_it_does_not_predict_holds_the_picture() {
    let mut scrolling = ready(100.);
    assert!(notch(&mut scrolling, 1., 0.));
    let before = scrolling.view(50.).offset;
    assert!(before > 0.);
    // The page may cancel the next one: not predicted, and nothing moves back.
    let mut answer = verdict();
    answer.cancelable = true;
    scrolling.verdict(answer, 0.);
    assert!(!notch(&mut scrolling, 1., 60.));
    for now in [60., 100., 300.] {
        assert_eq!(scrolling.view(now).offset, before);
    }
    // The page passes it: the real pictures lead again.
    show(&mut scrolling, page(100. + before));
    assert_eq!(scrolling.view(310.), View::default());
    assert!(!scrolling.active());
}

#[test]
fn a_sticky_layer_held_apart_stays_put_only_while_it_stays_held() {
    let header = BrowserBox {
        x: 0,
        y: 0,
        width: W,
        height: 48,
    };
    let layered = |held: Option<f64>| {
        let mut scrolling = Scrolling::default();
        scrolling.layer_picture(
            scroll(page(500.)),
            W,
            ROWS + 2 * MARGIN,
            vec![StickyLayer { area: header, held }],
        );
        scrolling.verdict(verdict(), 0.);
        scrolling
    };
    // Held 500 rows down at the top: held still moving down, and up less far.
    let mut down = layered(Some(500.));
    assert!(notch(&mut down, 1., 0.));
    assert!(down.view(50.).still.is_empty());
    assert!(notch(&mut layered(Some(500.)), -1., 0.));
    // Held less than a notch: moving up it would come loose partway.
    assert!(!notch(&mut layered(Some(20.)), -1., 0.));
    // In the page's flow at the top it sticks at once, so it is drawn as it was.
    let mut flowing = layered(None);
    assert!(notch(&mut flowing, 1., 0.));
    assert_eq!(flowing.view(50.).still, vec![header]);
    assert!(!notch(&mut layered(None), -1., 0.));
}

#[test]
fn a_notch_sent_before_the_answer_for_its_spot_moves_once_the_page_took_it() {
    let late = |change: fn(&mut BrowserWheelVerdict), moved: bool, at: f64| {
        let mut scrolling = Scrolling::default();
        show(&mut scrolling, page(100.));
        // The answer is for another spot.
        let mut answer = verdict();
        answer.y = 0.2;
        scrolling.verdict(answer, 0.);
        assert!(!notch(&mut scrolling, 1., 0.));
        if moved {
            let mut gliding = page(100.);
            gliding.to_y = 160.;
            show(&mut scrolling, gliding);
        }
        let mut answer = verdict();
        answer.run = BrowserWheelRun::Page;
        change(&mut answer);
        let started = scrolling.verdict(answer, at);
        (started, scrolling)
    };
    let (started, mut scrolling) = late(|_| {}, false, 10.);
    assert!(started);
    assert_eq!(scrolling.run.as_ref().unwrap().target, 160.);
    assert!(scrolling.view(20.).offset > 0.);
    // Not where a script may cancel it, nor outside the page's own wheel run, nor once
    // a picture moved for it, nor long after.
    assert!(!late(|answer| answer.cancelable = true, false, 10.).0);
    assert!(!late(|answer| answer.run = BrowserWheelRun::None, false, 10.).0);
    assert!(!late(|answer| answer.y = 0.2, false, 10.).0);
    assert!(!late(|_| {}, true, 10.).0);
    assert!(!late(|_| {}, false, WAIT_MS + 1.).0);
}
