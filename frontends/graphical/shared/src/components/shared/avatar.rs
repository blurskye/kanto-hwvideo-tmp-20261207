//! Pictures and faces, for bots only: an agent is its name, with no picture or
//! face. A bot is its uploaded picture, else the plush face its seed
//! draws (a lit body with a felt grain and two eyes), alive the way the mock's
//! `BotFace` is:
//! - alone, it glances about every few seconds, keeps one busy glance while it
//!   works, and inside an [`AvatarHost`] turns to the pointer;
//! - in a list row (`row`), it sits still looking away; hovering or keyboard
//!   focusing the row turns it to you with a new look and a blink, and while
//!   it works it changes look by itself (see [`reactions`]).
//!
//! When it needs you its eyes lift. Reduced motion keeps it still.
use crate::models::AppState;
use dioxus::{core::Task, prelude::*};
use kanto_frontend_shared::presentation::bot_face::{
    aim, body, bot_face, eyes, glance_jump, glance_wait_ms, hash, idle_glance, ink, mix, Eye, Face,
};
use reactions::{Expression, Look};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

mod reactions;

/// Styles for pictures, faces and clusters; included once by each surface that shows one.
pub(crate) const STYLE: &str = include_str!("avatar.css");

/// A bot's validated uploaded picture.
pub(crate) fn bot_picture(id: &str) -> Option<String> {
    try_consume_context::<Signal<AppState>>()
        .filter(|_| !id.is_empty())
        .and_then(|app| app.read().bots.by_id(id).map(|bot| bot.icon.clone()))
        .filter(|value| kanto_contracts::avatars::raster(value))
}

/// The names of these bots, joined for a tooltip.
fn bot_names(ids: &[String]) -> String {
    let app = try_consume_context::<Signal<AppState>>();
    ids.iter()
        .map(|id| {
            app.and_then(|app| app.read().bots.by_id(id).map(|bot| bot.name.clone()))
                .unwrap_or_else(|| id.clone())
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// An uploaded picture at `size`, with a typing badge while its owner works.
/// A picture that fails to load leaves nothing behind.
#[component]
pub(crate) fn Picture(src: String, size: u32, #[props(default)] working: bool) -> Element {
    let mut broken = use_signal(|| None::<String>);
    if broken.read().as_ref() == Some(&src) {
        return VNode::empty();
    }
    let still = crate::features::appearance::motion_reduced();
    rsx! {
        span { class: if still { "bot-avatar still" } else { "bot-avatar" }, aria_hidden: "true", style: "--size:{size}px",
            span { class: "bot-avatar-picture",
                img { src: src.clone(), alt: "", draggable: "false", onerror: move |_| broken.set(Some(src.clone())) }
            }
            if working {
                span { class: "bot-avatar-working", title: "Working", i {} i {} i {} }
            }
        }
    }
}

/// The pointer over an [`AvatarHost`], for faces that turn to it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Hover {
    /// Client pixels; `None` after a tap, which makes the eyes look straight out.
    at: Option<(f64, f64)>,
    /// The pointer is over the host: the eyes open a touch wider.
    hovering: bool,
    /// The eyes are on the pointer; this holds a moment after it leaves.
    noticed: bool,
}

/// Whether a row's faces react: the pointer is over the row, a key focused
/// it, or a tap holds it a moment.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Engaged {
    pointed: bool,
    focused: bool,
    tapped: bool,
}

impl Engaged {
    fn any(self) -> bool {
        self.pointed || self.focused || self.tapped
    }
}

#[derive(Clone, Copy)]
struct Host {
    hover: Signal<Hover>,
    engaged: Signal<Engaged>,
}

/// After `after`, run `then`; a newer call cancels it.
fn later(mut hold: Signal<Option<Task>>, after: Duration, then: impl FnOnce() + 'static) {
    if let Some(task) = hold.write().take() {
        task.cancel();
    }
    hold.set(Some(spawn(async move {
        futures_timer::Delay::new(after).await;
        then();
    })));
}

/// A row or page whose faces react to the pointer and to keyboard focus (the
/// mock's `data-avatar-host`).
#[component]
pub(crate) fn AvatarHost(
    #[props(into)] class: String,
    #[props(default)] role: Option<&'static str>,
    #[props(default)] label: Option<String>,
    #[props(default)] style: Option<String>,
    #[props(default)] oncontextmenu: Option<EventHandler<MouseEvent>>,
    children: Element,
) -> Element {
    let mut hover = use_signal(Hover::default);
    let mut engaged = use_signal(Engaged::default);
    let hold = use_signal(|| None::<Task>);
    let tap = use_signal(|| None::<Task>);
    let cancel_hold = move || {
        let mut held = hold;
        let task = held.write().take();
        if let Some(task) = task {
            task.cancel();
        }
    };
    let mut pressed = use_signal(|| false);
    use_context_provider(|| Host { hover, engaged });
    rsx! {
        div { class, role, aria_label: label, style, "data-avatar-host": "true",
            oncontextmenu: move |event| if let Some(handler) = oncontextmenu { handler.call(event) },
            onpointerenter: move |event: PointerEvent| {
                if event.pointer_type() != "touch" { engaged.with_mut(|e| e.pointed = true); }
            },
            onpointermove: move |event: PointerEvent| {
                if event.pointer_type() == "touch" { return; }
                cancel_hold();
                let point = event.client_coordinates();
                hover.set(Hover { at: Some((point.x, point.y)), hovering: true, noticed: true });
                if !engaged.peek().pointed { engaged.with_mut(|e| e.pointed = true); }
            },
            onpointerleave: move |event: PointerEvent| {
                if event.pointer_type() == "touch" { return; }
                hover.with_mut(|hover| hover.hovering = false);
                engaged.with_mut(|e| e.pointed = false);
                later(hold, Duration::from_millis(700), move || hover.with_mut(|hover| hover.noticed = false));
            },
            onpointerdown: move |event: PointerEvent| {
                pressed.set(true);
                if event.pointer_type() != "touch" { return; }
                // A tap makes the eyes look straight out, and plays a row's reaction, for a moment.
                hover.set(Hover { at: None, hovering: true, noticed: true });
                later(hold, Duration::from_millis(1200), move || hover.with_mut(|hover| { hover.noticed = false; hover.hovering = false; }));
                engaged.with_mut(|e| e.tapped = true);
                later(tap, Duration::from_millis(1200), move || engaged.with_mut(|e| e.tapped = false));
            },
            onpointerup: move |_| pressed.set(false),
            onpointercancel: move |_| pressed.set(false),
            // Keyboard focus only: a click's focus leaves the face alone.
            onfocusin: move |_| {
                let keyboard = !*pressed.peek();
                if engaged.peek().focused != keyboard { engaged.with_mut(|e| e.focused = keyboard); }
            },
            onfocusout: move |_| if engaged.peek().focused { engaged.with_mut(|e| e.focused = false) },
            {children}
        }
    }
}

/// Which looks are on screen: the current one, and the one fading out after a
/// New look. Kept outside signals so a change is seen in the render it happens.
struct Looks {
    current: String,
    leaving: Option<String>,
    generation: u32,
    changed: bool,
}

/// A bot's avatar: its uploaded picture, else its face. The look comes from
/// `seed`, else the bot's stored seed (found by `id`), else its id.
#[component]
pub(crate) fn BotAvatar(
    #[props(default)] id: String,
    #[props(default)] seed: String,
    size: u32,
    /// The bot is running: a busy look and, with `badge`, typing dots.
    #[props(default)]
    working: bool,
    /// The bot needs you: its eyes lift a little.
    #[props(default)]
    attention: bool,
    /// A list row's face: still at rest, reacting to its row.
    #[props(default)]
    row: bool,
    /// Show the typing dots while working; off where the row says it is running.
    #[props(default = true)]
    badge: bool,
) -> Element {
    let stored = try_consume_context::<Signal<AppState>>()
        .filter(|_| !id.is_empty())
        .and_then(|app| {
            app.read()
                .bots
                .by_id(&id)
                .map(|bot| (bot.avatar_seed.clone(), bot.icon.clone()))
        });
    let (stored_seed, stored_icon) = stored.unwrap_or_default();
    let look = [&seed, &stored_seed, &id]
        .into_iter()
        .find(|value| !value.is_empty())
        .cloned()
        .unwrap_or_default();
    let mut broken = use_signal(|| None::<String>);
    let picture = Some(stored_icon)
        .filter(|value| kanto_contracts::avatars::raster(value))
        .filter(|value| broken.read().as_deref() != Some(value.as_str()));
    let still = crate::features::appearance::motion_reduced();
    let alive = picture.is_none() && !still;
    let host = try_consume_context::<Host>();

    // Alone and idle, it drifts between its own glances.
    let mut wander = use_signal(|| 0u64);
    let drifting_alone = alive && !working && !row;
    let wander_look = look.clone();
    use_resource(use_reactive!(|wander_look, drifting_alone| async move {
        if !drifting_alone {
            return;
        }
        for step in 0u64.. {
            futures_timer::Delay::new(Duration::from_millis(glance_wait_ms(&wander_look, step)))
                .await;
            let jump = glance_jump(&wander_look, step);
            wander.with_mut(|wander| *wander += jump);
        }
    }));

    // Alone inside a host, it turns to the pointer, measured on each move
    // because the sidebar slides its panels with transforms.
    let hover = match host {
        Some(host) if alive && !row => (host.hover)(),
        _ => Hover::default(),
    };
    let mut pointer = use_signal(|| (0.0, 0.0));
    let mut element = use_signal(|| None::<Rc<MountedData>>);
    let measuring = use_hook(|| Rc::new(Cell::new(false)));
    let at = hover.at;
    use_effect(use_reactive!(|at| {
        let Some(host) = host else { return };
        if at.is_none() {
            if *pointer.peek() != (0.0, 0.0) {
                pointer.set((0.0, 0.0));
            }
            return;
        }
        if measuring.replace(true) {
            return;
        }
        let measuring = measuring.clone();
        spawn(async move {
            let node = element.peek().clone();
            if let Some(node) = node {
                if let Ok(rect) = node.get_client_rect().await {
                    if let Some(at) = host.hover.peek().at {
                        let rect = (
                            rect.origin.x,
                            rect.origin.y,
                            rect.size.width,
                            rect.size.height,
                        );
                        pointer.set(aim(rect, at));
                    }
                }
            }
            measuring.set(false);
        });
    }));

    // In a row: a look while engaged, a cycle while working, none at rest.
    let engaged = row && host.is_some_and(|host| (host.engaged)().any());
    let mut mood = use_signal(|| None::<Expression>);
    let mut blink = use_signal(|| (0u32, false));
    let mut drifting = use_signal(|| false);
    let mut hovers = use_signal(|| 0u64);
    let mut last_hover = use_signal(|| None::<Look>);
    let mut reacting = use_signal(|| None::<Task>);
    let reacting_look = look.clone();
    let reacts = row && alive;
    use_effect(use_reactive!(|reacting_look, reacts, engaged, working| {
        if let Some(task) = reacting.write().take() {
            task.cancel();
        }
        if *drifting.peek() {
            drifting.set(false);
        }
        if !reacts || !(engaged || working) {
            if mood.peek().is_some() {
                mood.set(None);
            }
            return;
        }
        let seed = reacting_look.clone();
        let mut blink_now = move |twice: bool| {
            blink.with_mut(|(count, double)| {
                *count += 1;
                *double = twice;
            })
        };
        let task = spawn(async move {
            use reactions::{blink_step, expression, first_blink_ms, hover_look, working_step};
            let sleep = |ms: u64| futures_timer::Delay::new(Duration::from_millis(ms));
            if working {
                // Hover does not interrupt a working face.
                let mut previous = None;
                let mut held = 0;
                for step in 0u64.. {
                    let (wait, next) = working_step(&seed, step, previous);
                    if step > 0 {
                        sleep(wait.saturating_sub(held)).await;
                    }
                    previous = Some(next);
                    mood.set(Some(expression(next, &seed)));
                    held = first_blink_ms(&seed, step);
                    sleep(held).await;
                    blink_now(false);
                }
                return;
            }
            let k = *hovers.peek();
            hovers.set(k + 1);
            let next = hover_look(&seed, k, *last_hover.peek());
            last_hover.set(Some(next));
            let face = expression(next, &seed);
            mood.set(Some(face));
            let first = first_blink_ms(&seed, k);
            sleep(first).await;
            blink_now(false);
            // The eyes drift a hair once the turn has settled.
            sleep(face.glide_ms.saturating_sub(first)).await;
            drifting.set(true);
            for n in 0u64.. {
                let (wait, twice) = blink_step(&seed, n);
                sleep(wait).await;
                blink_now(twice);
            }
        });
        reacting.set(Some(task));
    }));

    let mood = mood();
    let gaze = if row {
        mood.map_or_else(|| reactions::rest_gaze(&look), |mood| mood.gaze)
    } else if hover.noticed {
        pointer()
    } else {
        idle_glance(&look, wander(), working)
    };
    let lean = if !row && hover.noticed {
        pointer()
    } else {
        (0.0, 0.0)
    };
    let glide = mood.map_or(reactions::GLIDE_MS, |mood| mood.glide_ms);

    // A New look pops in over the old one as it fades; instant when still.
    let looks = use_hook(|| {
        Rc::new(RefCell::new(Looks {
            current: look.clone(),
            leaving: None,
            generation: 0,
            changed: false,
        }))
    });
    let mut faded = use_signal(|| 0u32);
    let _ = faded();
    let (leaving, entering, generation) = {
        let mut state = looks.borrow_mut();
        if state.current != look {
            let old = std::mem::replace(&mut state.current, look.clone());
            state.leaving = alive.then_some(old);
            state.generation += 1;
            state.changed = true;
        }
        let leaving = state.leaving.clone().filter(|old| *old != look);
        (leaving, state.changed && alive, state.generation)
    };
    let fading = looks.clone();
    use_resource(use_reactive!(|generation| {
        let fading = fading.clone();
        async move {
            if generation == 0 {
                return;
            }
            futures_timer::Delay::new(Duration::from_millis(140)).await;
            fading.borrow_mut().leaving = None;
            faded.with_mut(|count| *count += 1);
        }
    }));

    let face = picture.is_none().then(|| bot_face(&look));
    let mut class = String::from("bot-avatar");
    for (on, name) in [
        (row, " row"),
        (row && drifting(), " drifting"),
        (hover.hovering, " hovering"),
        (hover.noticed, " noticed"),
        (still, " still"),
        (attention, " attention"),
    ] {
        if on {
            class.push_str(name);
        }
    }
    let style = format!(
        "--size:{size}px;--glide:{glide}ms;--gx:{:.3};--gy:{:.3};--lx:{:.3};--ly:{:.3}",
        gaze.0, gaze.1, lean.0, lean.1
    );
    let (blinks, twice) = blink();
    let blinking = (row && blinks > 0).then(|| {
        format!(
            "{}{}",
            if blinks % 2 == 0 { "a" } else { "b" },
            if twice { "2" } else { "" }
        )
    });
    let uid = dioxus::core::current_scope_id().0;
    let mut shown: Vec<(String, &'static str)> = Vec::new();
    if face.is_some() {
        if let Some(old) = leaving {
            shown.push((old, "leaving"));
        }
        shown.push((look.clone(), if entering { "entering" } else { "" }));
    }
    let art = Art {
        size,
        still,
        row,
        mood,
    };
    rsx! {
        span { class, aria_hidden: "true", style,
            "data-shape": face.map(|face| face.shape.key()),
            "data-eyes": face.map(|face| face.eyes.key()),
            "data-look": row.then(|| mood.map_or("rest", |mood| mood.look.key())),
            "data-blink": blinking,
            onmounted: move |event: MountedEvent| element.set(Some(event.data())),
            if let Some(src) = picture {
                span { class: "bot-avatar-picture",
                    img { src: src.clone(), alt: "", draggable: "false", onerror: move |_| broken.set(Some(src.clone())) }
                }
            }
            for (seed, phase) in shown {
                svg { key: "{seed}", class: phase, view_box: "3 3 94 94", width: "{size}", height: "{size}",
                    {art.draw(&bot_face(&seed), &format!("ba{uid}-{:x}", hash(&seed)))}
                }
            }
            if working && badge {
                span { class: "bot-avatar-working", title: "Working", i {} i {} i {} }
            }
        }
    }
}

/// One eye, centred on 0,0.
fn eye_shape(eye: Eye) -> Element {
    match eye {
        Eye::Rect {
            x,
            y,
            width,
            height,
            rx,
        } => {
            rsx! { rect { "x": "{x}", "y": "{y}", "width": "{width}", "height": "{height}", "rx": "{rx}" } }
        }
        Eye::Circle { r } => rsx! { circle { "r": "{r}" } },
        Eye::Ellipse { rx, ry } => rsx! { ellipse { "rx": "{rx}", "ry": "{ry}" } },
    }
}

/// How a face is drawn this render.
#[derive(Clone, Copy)]
struct Art {
    size: u32,
    still: bool,
    row: bool,
    mood: Option<Expression>,
}

impl Art {
    /// The face inside the SVG: a body lit from above with a soft darker rim,
    /// felt grain when there is room for it (20px and up), and two eyes, dark
    /// on light colours. Gradient and filter ids are per avatar and per look,
    /// so an outgoing look keeps its own during the crossfade.
    fn draw(self, face: &Face, ids: &str) -> Element {
        let body = body(face.shape);
        let (left, right, lean) = eyes(face.eyes);
        let felt = self.size >= 20;
        let blink =
            (!self.still && !self.row).then(|| format!("animation-delay:{}s", face.blink_delay));
        let drift = format!("animation-delay:-{}ms", hash(ids) % 9000);
        let pose = |side: f64| {
            self.row.then(|| {
                let eye = self.mood.map_or(reactions::RESTING_EYES, |mood| {
                    if side < 0.0 {
                        mood.left
                    } else {
                        mood.right
                    }
                });
                format!("transform:{}", reactions::posed(eye, body.scale))
            })
        };
        rsx! {
            defs {
                linearGradient { id: "{ids}-fill", "x1": "0", "y1": "0", "x2": "0", "y2": "1",
                    stop { "offset": "0", "stop-color": mix(face.color, 255.0, 0.16) }
                    stop { "offset": ".55", "stop-color": face.color }
                    stop { "offset": "1", "stop-color": mix(face.color, 0.0, 0.16) }
                }
                radialGradient { id: "{ids}-top", "cx": ".5", "cy": ".12", "r": ".62",
                    stop { "offset": "0", "stop-color": "#fff", "stop-opacity": ".2" }
                    stop { "offset": "1", "stop-color": "#fff", "stop-opacity": "0" }
                }
                // Plush volume: the body darkens softly toward its rim, with no shine.
                radialGradient { id: "{ids}-rim", "cx": ".5", "cy": ".4", "r": ".62",
                    stop { "offset": ".55", "stop-color": "#000", "stop-opacity": "0" }
                    stop { "offset": "1", "stop-color": "#000", "stop-opacity": ".2" }
                }
                if felt {
                    // Felt: a fine grain laid softly over the body, and an edge that frays a fraction of a pixel.
                    filter { id: "{ids}-felt", "x": "-8%", "y": "-8%", "width": "116%", "height": "116%", "color-interpolation-filters": "sRGB",
                        feTurbulence { "type": "fractalNoise", "baseFrequency": ".5 .14", "numOctaves": "3", "seed": "4", "result": "nap" }
                        feColorMatrix { "in": "nap", "type": "matrix", "values": "0 0 0 1.3 -.15  0 0 0 1.3 -.15  0 0 0 1.3 -.15  0 0 0 0 1", "result": "grey" }
                        feBlend { "in": "grey", "in2": "SourceGraphic", "mode": "soft-light", "result": "napped" }
                        feComposite { "in": "napped", "in2": "SourceGraphic", "operator": "arithmetic", "k2": ".32", "k3": ".68", "result": "mixed" }
                        feComposite { "in": "mixed", "in2": "SourceGraphic", "operator": "in", "result": "body" }
                        feTurbulence { "type": "fractalNoise", "baseFrequency": ".8", "numOctaves": "1", "seed": "9", "result": "fuzz" }
                        feDisplacementMap { "in": "body", "in2": "fuzz", "scale": "3.4", "xChannelSelector": "R", "yChannelSelector": "G", "result": "frayed" }
                        feGaussianBlur { "in": "frayed", "stdDeviation": "1.4", "result": "halo" }
                        feMerge { feMergeNode { "in": "halo" } feMergeNode { "in": "frayed" } }
                    }
                }
            }
            g { class: "face",
                g { "filter": felt.then(|| format!("url(#{ids}-felt)")),
                    path { "d": body.path, "fill": "url(#{ids}-fill)" }
                    path { "d": body.path, "fill": "url(#{ids}-rim)" }
                    path { "d": body.path, "fill": "url(#{ids}-top)" }
                }
                g { class: "eyes", "fill": ink(face.light),
                    g { class: "drift", style: drift,
                        for (side, eye) in [(-1.0f64, left), (1.0, right)] {
                            g { key: "{side}", "transform": "translate({50.0 + side * body.apart} {body.eye_y}) rotate({-side * lean}) scale({body.scale})",
                                g { class: "eye-open", style: pose(side),
                                    g { class: "eye", style: blink.clone(), {eye_shape(eye)} }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// A group chat's face: the bots in it, up to four, later ones on top. Two sit
/// larger, corner to corner; three sit two over one; four in a 2×2 that
/// overlaps a little. Every face reacts to the row on its own.
#[component]
pub(crate) fn BotCluster(
    ids: Vec<String>,
    size: u32,
    /// Someone in the group is working: one set of typing dots on the corner.
    #[props(default)]
    working: bool,
    #[props(default = true)] badge: bool,
) -> Element {
    let shown: Vec<String> = ids.into_iter().take(4).collect();
    let count = shown.len();
    let share = cluster_share(count);
    let mini = (f64::from(size) * share).round() as u32;
    let spots = cluster_spots(count, share);
    let still = crate::features::appearance::motion_reduced();
    rsx! {
        span { class: if still { "bot-cluster still" } else { "bot-cluster" }, aria_hidden: "true", "data-count": "{count}",
            style: "--size:{size}px",
            for (id, spot) in shown.into_iter().zip(spots) {
                span { key: "{id}", class: "bot-cluster-spot", style: spot,
                    BotAvatar { id: id.clone(), size: mini, row: true, badge: false, working }
                }
            }
            if working && badge {
                span { class: "bot-avatar-working", title: "Working", i {} i {} i {} }
            }
        }
    }
}

/// Each face's share of a cluster of `count`.
fn cluster_share(count: usize) -> f64 {
    match count {
        1 => 1.0,
        2 => 0.62,
        _ => 0.54,
    }
}

/// Where each face's top-left corner sits, as `left` and `top` percentages of the box.
fn cluster_spots(count: usize, share: f64) -> Vec<String> {
    let (far, near) = (1.0 - share - 0.045, 0.045);
    let spots = match count {
        0 => Vec::new(),
        1 => vec![(0.0, 0.0)],
        2 => vec![(0.0, 0.0), (1.0 - share, 1.0 - share)],
        3 => vec![(near, near), (far, near), ((1.0 - share) / 2.0, far)],
        _ => vec![(near, near), (far, near), (near, far), (far, far)],
    };
    spots
        .into_iter()
        .map(|(left, top)| format!("left:{:.1}%;top:{:.1}%", left * 100.0, top * 100.0))
        .collect()
}

/// The mark of a chat a bot runs: the bot's own face, plain, for its chat and
/// every chat it started; a group chat's faces together. Tabs and sidebar
/// rows use it. Its row's own spinner is the running mark, so no dots here.
#[component]
pub(crate) fn BotMark(bots: Vec<String>, size: u32, #[props(default)] working: bool) -> Element {
    if bots.is_empty() {
        return VNode::empty();
    }
    let names = bot_names(&bots);
    rsx! {
        span { class: "bot-mark", title: names, style: "--bot-mark:{size}px",
            if bots.len() > 1 {
                BotCluster { ids: bots, size, working, badge: false }
            } else {
                BotAvatar { id: bots[0].clone(), size, row: true, working, badge: false }
            }
        }
    }
}

/// A project a bot made: the folder, with the bot's small face on its
/// lower-right corner, so it never reads as the bot itself.
#[component]
pub(crate) fn BadgedIcon(icon: String, size: u32, bot: String) -> Element {
    let badge = ((f64::from(size) * 0.85).round() as u32).max(14);
    let names = bot_names(std::slice::from_ref(&bot));
    rsx! {
        span { class: "badged-icon", style: "--badged-icon:{size}px",
            crate::features::settings::kit::SkIcon { name: icon, size }
            span { class: "badged-icon-badge", title: names,
                BotAvatar { id: bot, size: badge, row: true, badge: false }
            }
        }
    }
}

#[cfg(test)]
mod tests;
