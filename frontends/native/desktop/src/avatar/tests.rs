use super::art::{self, Affine};
use super::pose::{self, Tween, Wander, DRIFT};
use super::*;
use gpui::TestAppContext;
use kanto_frontend_shared::presentation::bot_face::{
    body, eyes, glance_wait_ms, ink, mix, GLANCES,
};

fn vectors() -> Vec<serde_json::Value> {
    let file: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../shared/src/presentation/bot_face/vectors.json"
    ))
    .unwrap();
    file["vectors"].as_array().unwrap().clone()
}

#[test]
fn every_vector_draws_its_body_colours_felt_and_eyes() {
    let vectors = vectors();
    assert!(!vectors.is_empty(), "the shared bot-face vectors are empty");
    for want in vectors {
        let seed = want["seed"].as_str().unwrap();
        let face = bot_face(seed);
        assert_eq!(face.color, want["color"].as_str().unwrap(), "{seed}");
        let svg = art::body_svg(&face, art::felt(44.), 128, art::UPRIGHT);
        assert!(svg.contains(body(face.shape).path), "{seed}");
        for colour in [
            face.color.to_owned(),
            mix(face.color, 255.0, 0.16),
            mix(face.color, 0.0, 0.16),
        ] {
            assert!(
                svg.contains(&format!("stop-color=\"{colour}\"")),
                "{seed}: {colour}"
            );
        }
        assert!(
            svg.contains("feTurbulence") && svg.contains("filter=\"url(#felt)\""),
            "{seed}"
        );
        // Under 20px the grain turns to mud, so small faces stay flat.
        let small = art::body_svg(&face, art::felt(16.), 40, art::UPRIGHT);
        assert!(
            !small.contains("feTurbulence") && !small.contains("url(#felt)"),
            "{seed}"
        );
        assert!(
            small.contains("url(#rim)") && small.contains("url(#top)"),
            "{seed}"
        );

        // Each eye's outline spans the eye's own size, and the ink follows the body.
        let (left, right, _) = eyes(face.eyes);
        for eye in [left, right] {
            let (start, segments) = art::eye_outline(eye);
            let points: Vec<(f32, f32)> = std::iter::once(start)
                .chain(segments.iter().map(|[_, _, end]| *end))
                .collect();
            let span = |pick: fn(&(f32, f32)) -> f32| {
                let values = points.iter().map(pick);
                values.clone().fold(f32::MIN, f32::max) - values.fold(f32::MAX, f32::min)
            };
            let (width, height) = eye.size();
            assert!((span(|p| p.0) - width as f32).abs() < 1e-4, "{seed}");
            assert!((span(|p| p.1) - height as f32).abs() < 1e-4, "{seed}");
        }
        let light = want["light"].as_bool().unwrap();
        assert_eq!(
            art::hex(ink(light)),
            art::hex(if light { "#2a2238" } else { "#fbefdc" })
        );
    }
}

#[test]
fn the_eyes_sit_where_the_mock_puts_them() {
    let face = bot_face("kanto");
    let body = body(face.shape);
    let (left, right) = (
        art::eye_place(&face, -1., 1., 1.).apply((0., 0.)),
        art::eye_place(&face, 1., 1., 1.).apply((0., 0.)),
    );
    assert_eq!(left, (50. - body.apart as f32, body.eye_y as f32));
    assert_eq!(right, (50. + body.apart as f32, body.eye_y as f32));
    // A blink squashes the eye about its centre; the face leans about its base at 50,94.
    let blinking = art::eye_place(&face, 1., 1., 0.12).apply((0., 10.));
    assert!((blinking.1 - body.eye_y as f32 - 10. * body.scale as f32 * 0.12).abs() < 1e-3);
    let base = art::face_transform(art::lean((1., 0.))).apply((50., 94.));
    assert!((base.0 - 52.).abs() < 1e-4 && (base.1 - 94.).abs() < 1e-4);
    assert_eq!(art::lean((0., 0.)), art::UPRIGHT);
    let round = Affine::rotate(90.).apply((1., 0.));
    assert!(round.0.abs() < 1e-6 && (round.1 - 1.).abs() < 1e-6);
}

#[test]
fn blinks_dots_and_new_looks_keep_the_mock_timing() {
    assert_eq!(pose::blink(-1.), 1.);
    assert_eq!(pose::blink(1.), 1.);
    assert!((pose::blink(0.955 * pose::BLINK) - 0.12).abs() < 1e-3);
    assert!((pose::blink(pose::BLINK - 1e-6) - 1.).abs() < 1e-2);
    assert!((pose::until_blink(0.) - 0.93 * pose::BLINK).abs() < 1e-9);
    assert_eq!(pose::until_blink(0.94 * pose::BLINK), 0.);
    // Each dot rises in turn, .15s after the one before, to .7 of a dot at 30%.
    let near = |(lift, opacity): (f32, f32), want: (f32, f32)| {
        (lift - want.0).abs() < 1e-3 && (opacity - want.1).abs() < 1e-3
    };
    assert!(near(pose::dot(0.33, 0), (-0.7, 1.)));
    assert!(near(pose::dot(0.33 + 0.15, 1), (-0.7, 1.)));
    assert!(near(pose::dot(0.165, 0), (-0.35, 0.775)));
    assert_eq!(pose::dot(0.1, 2), (0., 1.));
    assert_eq!(pose::dot(0.9, 0), (0., 0.55));
    assert_eq!(pose::entering(Duration::ZERO), (0.82, 0.));
    assert!(near(pose::entering(pose::ENTER), (1., 1.)));
    assert_eq!(pose::leaving(pose::LEAVE), 0.);
}

#[test]
fn transitions_restart_from_where_they_are_and_still_faces_jump() {
    let start = Instant::now();
    let mut tween = Tween::new([0.], start);
    tween.aim([1.], DRIFT, false, start);
    let half = start + Duration::from_millis(450);
    let midway = tween.value(half)[0];
    assert!(midway > 0. && midway < 1. && tween.moving(half));
    tween.aim([0.], DRIFT, false, half);
    assert_eq!(tween.value(half)[0], midway);
    tween.aim([5.], DRIFT, true, half);
    assert_eq!(tween.value(half), [5.]);
    assert!(!tween.moving(half));
}

#[test]
fn the_glance_timer_steps_on_its_own_clock_and_stops_when_it_must() {
    let start = Instant::now();
    let mut wander = Wander::default();
    let first = wander.tick("kanto", true, start).unwrap();
    assert_eq!(
        first - start,
        Duration::from_millis(glance_wait_ms("kanto", 0))
    );
    let next = wander.tick("kanto", true, first).unwrap();
    assert_eq!(wander.wander, glance_jump_for("kanto", 0));
    assert_eq!(
        next - first,
        Duration::from_millis(glance_wait_ms("kanto", 1))
    );
    assert_eq!(wander.tick("kanto", false, next), None);
    assert_eq!(
        wander.wander,
        glance_jump_for("kanto", 0),
        "the glance stays"
    );
}

fn glance_jump_for(look: &str, step: u64) -> u64 {
    kanto_frontend_shared::presentation::bot_face::glance_jump(look, step)
}

const RECT: (f64, f64, f64, f64) = (100., 100., 44., 44.);

fn input(look: &str, working: bool, attention: bool, still: bool) -> Input<'_> {
    Input {
        look,
        working,
        attention,
        still,
        animate_dots: working && !still,
    }
}

#[gpui::test]
fn reduced_motion_holds_a_still_face_with_no_timers(cx: &mut TestAppContext) {
    let now = Instant::now();
    let state = cx.new(|_| State::new("kanto", now));
    let hover = (Some(point(px(400.), px(122.))), true, true);
    let (frame, moving) = state.update(cx, |state, cx| {
        state.frame(&input("kanto", true, true, true), RECT, hover, now, cx)
    });
    assert!(!moving);
    // The busy glance and the lift, at once; no gaze, widening or blink.
    assert_eq!(frame.pose.gaze, [0.45 * 12., -3. - 0.55 * 15.]);
    assert_eq!(frame.pose.lean, art::UPRIGHT);
    assert_eq!((frame.pose.widen, frame.pose.blink), (1., 1.));
    state.read_with(cx, |state, _| assert!(state.wake.is_none()));

    let later = now + Duration::from_secs(30);
    let (frame, _) = state.update(cx, |state, cx| {
        state.frame(&input("kanto", false, false, true), RECT, hover, later, cx)
    });
    let idle = idle_glance("kanto", 0, false);
    assert_eq!(frame.pose.gaze, [idle.0 as f32 * 12., idle.1 as f32 * 15.]);
    state.read_with(cx, |state, _| {
        assert!(state.wake.is_none());
        assert_eq!(state.wander.wander, 0, "no glances while still");
    });
}

#[gpui::test]
fn a_moving_face_turns_to_the_pointer_and_wakes_for_its_next_glance(cx: &mut TestAppContext) {
    let now = Instant::now();
    let state = cx.new(|_| State::new("kanto", now));
    let (_, moving) = state.update(cx, |state, cx| {
        state.frame(
            &input("kanto", false, false, false),
            RECT,
            (None, false, false),
            now,
            cx,
        )
    });
    assert!(moving, "drifting to its first glance");
    let settled = now + Duration::from_millis(950);
    let (frame, moving) = state.update(cx, |state, cx| {
        state.frame(
            &input("kanto", false, false, false),
            RECT,
            (None, false, false),
            settled,
            cx,
        )
    });
    let idle = idle_glance("kanto", 0, false);
    assert!(GLANCES.contains(&idle));
    assert_eq!(frame.pose.gaze, [idle.0 as f32 * 12., idle.1 as f32 * 15.]);
    assert!(!moving);
    state.read_with(cx, |state, _| {
        assert!(state.wake.is_some(), "wakes for the next glance")
    });

    // Far right of the avatar: full travel, quickly, with the face leaning in and eyes wider.
    let hover = (Some(point(px(400.), px(122.))), true, true);
    let turned = settled + Duration::from_millis(200);
    state.update(cx, |state, cx| {
        state.frame(
            &input("kanto", false, false, false),
            RECT,
            hover,
            settled,
            cx,
        )
    });
    let (frame, _) = state.update(cx, |state, cx| {
        state.frame(
            &input("kanto", false, false, false),
            RECT,
            hover,
            turned,
            cx,
        )
    });
    assert_eq!(frame.pose.gaze, [12., 0.]);
    assert_eq!(frame.pose.lean, art::lean((1., 0.)));
    assert!((frame.pose.widen - 1.1).abs() < 1e-6);
}

#[gpui::test]
fn a_new_look_pops_in_over_the_old_one_unless_still(cx: &mut TestAppContext) {
    let now = Instant::now();
    let state = cx.new(|_| State::new("kanto", now));
    state.update(cx, |state, _| state.show("juno", false, false, now));
    state.read_with(cx, |state, _| {
        let layers = state.layers(now);
        assert_eq!(layers.len(), 2);
        assert_eq!(
            (layers[0].0.as_str(), layers[0].1, layers[0].2),
            ("kanto", true, 1.)
        );
        assert_eq!(
            (layers[1].0.as_str(), layers[1].2, layers[1].3),
            ("juno", 0., 0.82)
        );
    });
    let done = now + pose::ENTER;
    state.update(cx, |state, _| state.show("juno", false, false, done));
    state.read_with(cx, |state, _| assert_eq!(state.layers(done).len(), 1));
    state.update(cx, |state, _| state.show("quill", true, true, done));
    state.read_with(cx, |state, _| {
        assert_eq!(state.layers(done), vec![("quill".into(), false, 1., 1.)]);
        assert_eq!(state.working_since, Some(done));
    });
}

#[test]
fn a_body_rasterises_to_straight_bgra_with_its_colour() {
    let face = bot_face("kanto");
    let image = art::rasterize(art::body_svg(&face, true, 126, art::UPRIGHT).as_bytes())
        .expect("the mock's SVG renders");
    let bytes = image.as_bytes(0).unwrap();
    let size = image.size(0);
    assert_eq!((size.width.0, size.height.0), (126, 126));
    let at = |x: usize, y: usize| &bytes[(y * 126 + x) * 4..(y * 126 + x) * 4 + 4];
    // The raster's corner lies outside the body; its middle is the orange body (#f7891f), blue
    // first.
    assert_eq!(at(0, 0)[3], 0);
    let [b, g, r, a] = at(63, 63).try_into().unwrap();
    assert_eq!(a, 255);
    assert!(r > 200 && (110..190).contains(&g) && b < 90, "{r} {g} {b}");
}

#[test]
fn premultiplied_rgba_becomes_straight_bgra() {
    let mut pixel = [100, 50, 0, 128];
    art::unpremultiply_bgra(&mut pixel);
    assert_eq!(pixel, [0, 100, 199, 128]);
    let mut clear = [0, 0, 0, 0];
    art::unpremultiply_bgra(&mut clear);
    assert_eq!(clear, [0, 0, 0, 0]);
}

#[test]
fn clusters_size_their_faces_like_the_mock() {
    assert_eq!(cluster_face(44., 2), 27.);
    assert_eq!(cluster_face(44., 3), 22.);
    assert_eq!(cluster_face(16., 4), 8.);
}

#[test]
fn a_bot_shows_its_validated_picture_or_uses_its_seed() {
    let bot = |icon: &str, seed: &str| -> Bot {
        serde_json::from_value(serde_json::json!({
            "id": "b", "name": "B", "icon": icon, "avatar_seed": seed,
            "instructions": "", "agent_id": "", "provider": "", "model": "",
            "thinking_variant": "", "created_at": 0
        }))
        .unwrap()
    };
    let mut pixels = Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(1, 1)
        .write_to(&mut pixels, image::ImageFormat::Png)
        .unwrap();
    let png = format!(
        "data:image/png;base64,{}",
        STANDARD.encode(pixels.into_inner())
    );
    assert_eq!(
        Look::of(&bot(&png, "s")).picture.as_deref(),
        Some(png.as_str())
    );
    let rendered = decode(&png).expect("the PNG raster renders");
    let size = rendered.size(0);
    assert_eq!((size.width.0, size.height.0), (1, 1));

    // Append whole base64 blocks to go just over the data URL limit.
    let blocks = (kanto_contracts::avatars::MAX_BYTES - png.len()) / 4 + 1;
    let oversized = format!("{png}{}", "AAAA".repeat(blocks));
    assert!(decode(&oversized).is_none());
    assert!(decode("agent").is_none());
    assert!(decode("data:image/svg+xml;base64,AAAA").is_none());
    assert_eq!(Look::of(&bot("", "")).seed, "b");
    assert_eq!(Look::of(&bot("", "s")).seed, "s");
    assert!(decode("data:image/png;base64,iVBORw0KGgo=").is_none());
    assert!(decode("data:image/gif;base64,AAAA").is_none());
}

#[test]
fn a_body_raster_has_twice_the_device_pixels_and_covers_the_margin() {
    assert_eq!(art::raster_pixels(44., 1.), 118);
    assert_eq!(art::raster_pixels(16., 2.), 86);
    let at = |value: f32| gpui::px(value);
    let face = Bounds::new(point(at(10.), at(10.)), size(at(94.), at(94.)));
    let raster = art::raster_bounds(face);
    let near = |got: Pixels, want: f32| (f32::from(got) - want).abs() < 1e-3;
    assert!(near(raster.origin.x, 10. - art::MARGIN));
    assert!(near(raster.origin.y, 10. - art::MARGIN));
    assert!(near(raster.size.width, 94. + 2. * art::MARGIN));
}
