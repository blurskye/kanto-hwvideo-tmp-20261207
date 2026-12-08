//! Wheel prediction for the live page. A mouse-wheel notch moves the picture at once,
//! along the curve the browser's own smooth scroll follows, into rows of page the
//! engine paints past the viewport. It only predicts what the browser said a wheel at
//! that spot will do; anything else is just forwarded. A notch sent before the browser
//! answered for its spot moves the picture once the answer says the page took it,
//! while no picture has moved for it yet. The picture on screen never
//! moves backward while the page catches up: a real picture behind the prediction
//! keeps the prediction, one ahead of it takes over. Times are milliseconds on any
//! steady clock; positions are in picture pixels.
use kanto_contracts::browser::{
    BrowserBox, BrowserPageScroll, BrowserVideoScroll, BrowserWheelRun, BrowserWheelVerdict,
};

/// Page pixels the viewers send for one mouse-wheel notch.
pub const NOTCH_PIXELS: f64 = 57.;
/// The wheel's spot and the spot the browser answered for may differ by this much.
const POINTER_SLACK: f64 = 2.5;
/// A wheel run the browser called the page's own is trusted this long after the last
/// wheel, well inside the browser's own 1.5 s wheel transaction.
const RUN_TRUST_MS: f64 = 1000.;
/// A prediction no picture reaches this long after its last notch, with the page at
/// rest, was wrong: it eases back over BLEND_MS.
const LATE_MS: f64 = 400.;
const BLEND_MS: f64 = 150.;
/// A notch sent before the browser answered for its spot still moves the picture when
/// the answer comes this soon after it.
const WAIT_MS: f64 = 120.;
/// Boxes that stay put may cover at most this share of the viewport.
const MAX_STILL_SHARE: f64 = 0.5;
/// A box this close to an edge touches it.
const EDGE: f64 = 1.;
/// Closer than this, two positions are the same.
const SAME: f64 = 0.5;

// Gecko's mouse-wheel smooth scroll (ScrollAnimationBezierPhysics and its preferences).
const MIN_MS: f64 = 50.;
const MAX_MS: f64 = 200.;
const INTERVAL_RATIO: f64 = 2.;
const VELOCITY_WEIGHT: f64 = 0.25;
const STOP_WEIGHT: f64 = 0.4;

/// Gecko's SMILKeySpline: a cubic Bezier timing curve from (0, 0) to (1, 1).
#[derive(Clone, Copy, Debug)]
struct Spline {
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
    samples: [f64; SAMPLES],
}

const SAMPLES: usize = 11;
const SAMPLE_STEP: f64 = 1. / (SAMPLES as f64 - 1.);
const NEWTON_ITERATIONS: usize = 4;
const NEWTON_MIN_SLOPE: f64 = 0.02;
const SUBDIVISION_PRECISION: f64 = 0.000_000_1;
const SUBDIVISION_MAX_ITERATIONS: usize = 10;

fn coefficients(a1: f64, a2: f64) -> (f64, f64, f64) {
    (1. - 3. * a2 + 3. * a1, 3. * a2 - 6. * a1, 3. * a1)
}

fn bezier(t: f64, a1: f64, a2: f64) -> f64 {
    let (a, b, c) = coefficients(a1, a2);
    ((a * t + b) * t + c) * t
}

fn bezier_slope(t: f64, a1: f64, a2: f64) -> f64 {
    let (a, b, c) = coefficients(a1, a2);
    3. * a * t * t + 2. * b * t + c
}

impl Spline {
    fn new(x1: f64, y1: f64, x2: f64, y2: f64) -> Self {
        let mut samples = [0.; SAMPLES];
        for (index, sample) in samples.iter_mut().enumerate() {
            *sample = bezier(index as f64 * SAMPLE_STEP, x1, x2);
        }
        Self {
            x1,
            y1,
            x2,
            y2,
            samples,
        }
    }

    fn value(&self, x: f64) -> f64 {
        if self.x1 == self.y1 && self.x2 == self.y2 {
            return x;
        }
        bezier(self.t_for_x(x), self.y1, self.y2)
    }

    /// The curve's slope along x and along y where it is at x.
    fn derivatives(&self, x: f64) -> (f64, f64) {
        let t = self.t_for_x(x);
        (
            bezier_slope(t, self.x1, self.x2),
            bezier_slope(t, self.y1, self.y2),
        )
    }

    fn t_for_x(&self, x: f64) -> f64 {
        if x == 1. {
            return 1.;
        }
        let mut start = 0.;
        let mut sample = 1;
        while sample != SAMPLES - 1 && self.samples[sample] <= x {
            start += SAMPLE_STEP;
            sample += 1;
        }
        sample -= 1;
        let distance =
            (x - self.samples[sample]) / (self.samples[sample + 1] - self.samples[sample]);
        let mut guess = start + distance * SAMPLE_STEP;
        let slope = bezier_slope(guess, self.x1, self.x2);
        if slope >= NEWTON_MIN_SLOPE {
            for _ in 0..NEWTON_ITERATIONS {
                let slope = bezier_slope(guess, self.x1, self.x2);
                if slope == 0. {
                    return guess;
                }
                guess -= (bezier(guess, self.x1, self.x2) - x) / slope;
            }
            guess
        } else if slope == 0. {
            guess
        } else {
            let (mut low, mut high, mut t) = (start, start + SAMPLE_STEP, start);
            for _ in 0..SUBDIVISION_MAX_ITERATIONS {
                t = low + (high - low) / 2.;
                let off = bezier(t, self.x1, self.x2) - x;
                if off > 0. {
                    high = t;
                } else {
                    low = t;
                }
                if off.abs() <= SUBDIVISION_PRECISION {
                    break;
                }
            }
            t
        }
    }
}

/// One axis of Gecko's Bezier smooth scroll: each notch moves the destination, and
/// the glide restarts from where it is, at its current speed, with a length that
/// follows how fast the notches come.
#[derive(Clone, Copy, Debug)]
struct Glide {
    from: f64,
    to: f64,
    start: f64,
    length: f64,
    spline: Spline,
    /// The last three notch times, newest first.
    history: [f64; 3],
    first: bool,
}

impl Glide {
    fn new(at: f64, now: f64) -> Self {
        Self {
            from: at,
            to: at,
            start: now,
            length: 0.,
            spline: Spline::new(0., 0., 1. - STOP_WEIGHT, 1.),
            history: [now; 3],
            first: true,
        }
    }

    fn update(&mut self, now: f64, to: f64, velocity: f64) {
        if self.first {
            let longest = MAX_MS / INTERVAL_RATIO;
            self.history[0] = now - longest;
            self.history[1] = self.history[0] - longest;
            self.history[2] = self.history[1] - longest;
        }
        // Gecko averages the last three intervals in whole milliseconds.
        let interval = ((now - self.history[2]) / 3.).trunc();
        self.history = [now, self.history[0], self.history[1]];
        let length = (interval * INTERVAL_RATIO).trunc().clamp(MIN_MS, MAX_MS);
        let mut velocity = velocity;
        if !self.first {
            if to == self.to && now + length > self.start + self.length {
                return;
            }
            velocity = self.velocity_at(now);
            self.from = self.position_at(now);
        }
        self.start = now;
        self.length = length;
        self.to = to;
        self.spline = if to == self.from {
            Spline::new(0., 0., 1. - STOP_WEIGHT, 1.)
        } else {
            let slope = velocity * (length / 1000.) / (to - self.from);
            let norm = (1. + slope * slope).sqrt();
            Spline::new(
                VELOCITY_WEIGHT / norm,
                VELOCITY_WEIGHT * slope / norm,
                1. - STOP_WEIGHT,
                1.,
            )
        };
        self.first = false;
    }

    fn finished(&self, now: f64) -> bool {
        now > self.start + self.length
    }

    fn progress(&self, now: f64) -> f64 {
        if self.length <= 0. {
            1.
        } else {
            ((now - self.start) / self.length).clamp(0., 1.)
        }
    }

    fn position_at(&self, now: f64) -> f64 {
        if self.finished(now) {
            return self.to;
        }
        let done = self.spline.value(self.progress(now));
        (1. - done) * self.from + done * self.to
    }

    /// Picture pixels per second.
    fn velocity_at(&self, now: f64) -> f64 {
        if self.finished(now) {
            return 0.;
        }
        let (dt, dy) = self.spline.derivatives(self.progress(now));
        if dt == 0. {
            return if dy >= 0. { f64::MAX } else { f64::MIN };
        }
        dy / dt * (self.to - self.from) / (self.length / 1000.)
    }
}

/// The last real picture: its rows and where the page was in it.
#[derive(Clone, Copy, Debug, Default)]
struct Frame {
    width: u32,
    above: u32,
    rows: u32,
    below: u32,
    overscan: bool,
    page: Option<BrowserPageScroll>,
}

#[derive(Clone, Debug)]
struct Run {
    down: bool,
    glide: Glide,
    target: f64,
    last_notch: f64,
    still: Vec<BrowserBox>,
}

/// A notch forwarded without a prediction, and the page as it was then.
#[derive(Clone, Copy, Debug)]
struct Waiting {
    x: f64,
    y: f64,
    dy: f64,
    at: f64,
    page_y: f64,
    to_y: f64,
}

#[derive(Clone, Debug)]
struct Blend {
    offset: f64,
    start: f64,
    still: Vec<BrowserBox>,
}

/// What to draw: how many picture rows past the real picture's viewport top the
/// viewport starts, and boxes that stay put, drawn from the real picture where they
/// are (viewport pixels).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub offset: f64,
    pub still: Vec<BrowserBox>,
}

/// A sticky layer of the root page in the last layer picture: where it shows (viewport
/// pixels) and, while the engine holds it apart from the page's scroll layers, how
/// many rows down from where the page would put it (up when negative).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StickyLayer {
    pub area: BrowserBox,
    pub held: Option<f64>,
}

/// The rows of the shown picture: page rows sit between above and below.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rows {
    pub above: u32,
    pub rows: u32,
    pub below: u32,
}

#[derive(Debug, Default)]
pub struct Scrolling {
    frame: Frame,
    verdict: Option<BrowserWheelVerdict>,
    run: Option<Run>,
    blend: Option<Blend>,
    /// The page position last drawn while a run goes on.
    shown: Option<f64>,
    last_wheel: Option<f64>,
    moved_since_wheel: bool,
    /// The picture is the page's layers: fixed boxes are surfaces of their own that
    /// never move with the page.
    layered: bool,
    /// The root page's sticky layers in the last layer picture.
    sticky: Vec<StickyLayer>,
    waiting: Option<Waiting>,
}

impl Scrolling {
    /// Whether pictures are the page's layers (see `browser_layers`) rather than video.
    pub fn layers(&mut self, layered: bool) {
        if self.layered != layered {
            self.layered = layered;
            self.stop();
        }
    }

    /// A new picture made of the page's layers (see `picture`), with the root page's
    /// sticky layers in it.
    pub fn layer_picture(
        &mut self,
        scroll: Option<BrowserVideoScroll>,
        width: u32,
        height: u32,
        sticky: Vec<StickyLayer>,
    ) {
        self.layers(true);
        self.sticky = sticky;
        self.picture(scroll, width, height);
    }

    /// The browser's answer to what a new wheel at the pointer does, at now. Returns
    /// whether the picture now moves for a notch sent before it.
    pub fn verdict(&mut self, verdict: BrowserWheelVerdict, now: f64) -> bool {
        self.verdict = Some(verdict);
        self.late_start(now)
    }

    /// A notch went out before the browser answered for its spot. Once the answer says
    /// the page's own wheel run took it, where no page script can cancel it, and no
    /// picture has moved for it yet, the picture moves for it after all.
    fn late_start(&mut self, now: f64) -> bool {
        let Some(waiting) = self.waiting.take() else {
            return false;
        };
        let (Some(page), Some(verdict)) = (self.frame.page, self.verdict.as_ref()) else {
            return false;
        };
        if now < waiting.at
            || now - waiting.at > WAIT_MS
            || verdict.cancelable
            || !matches!(verdict.run, BrowserWheelRun::Page)
            || self.run.is_some()
            || self.blend.is_some()
            || (page.y - waiting.page_y).abs() >= SAME
            || (page.to_y - waiting.to_y).abs() >= SAME
        {
            return false;
        }
        let Some((down, target, still)) =
            self.target(waiting.x, waiting.y, 0., waiting.dy, true, true)
        else {
            return false;
        };
        let mut glide = Glide::new(page.y, waiting.at);
        glide.update(waiting.at, target, 0.);
        self.shown = Some(page.y);
        self.run = Some(Run {
            down,
            glide,
            target,
            last_notch: waiting.at,
            still,
        });
        true
    }

    /// A new real picture is on screen, width x height pixels with all its rows.
    pub fn picture(&mut self, scroll: Option<BrowserVideoScroll>, width: u32, height: u32) {
        let frame = match scroll {
            Some(scroll) if scroll.above + scroll.below < height => Frame {
                width,
                above: scroll.above,
                rows: height - scroll.above - scroll.below,
                below: scroll.below,
                overscan: scroll.overscan,
                page: scroll.page,
            },
            _ => Frame {
                width,
                rows: height,
                ..Frame::default()
            },
        };
        let resized = (frame.width, frame.rows) != (self.frame.width, self.frame.rows);
        self.frame = frame;
        if resized || frame.page.is_none() || !frame.overscan {
            self.stop();
        }
    }

    /// The pointer moved: the browser ends its wheel run on its own soon.
    pub fn pointer_moved(&mut self) {
        self.moved_since_wheel = true;
    }

    /// The page, tab or picture changed under any prediction.
    pub fn clear(&mut self) {
        self.stop();
        self.verdict = None;
        self.last_wheel = None;
        self.waiting = None;
    }

    fn stop(&mut self) {
        self.run = None;
        self.blend = None;
        self.shown = None;
    }

    pub fn rows(&self) -> Rows {
        Rows {
            above: self.frame.above,
            rows: self.frame.rows,
            below: self.frame.below,
        }
    }

    /// Whether the picture moves on its own, so every display frame needs drawing.
    pub fn active(&self) -> bool {
        self.run.is_some() || self.blend.is_some()
    }

    /// A wheel at x, y (fractions of the page) went to the browser. Returns whether
    /// the picture predicts it.
    pub fn wheel(&mut self, x: f64, y: f64, dx: f64, dy: f64, notch: bool, now: f64) -> bool {
        let trusted = self
            .last_wheel
            .is_some_and(|last| now >= last && now - last <= RUN_TRUST_MS)
            && !self.moved_since_wheel;
        self.last_wheel = Some(now);
        self.moved_since_wheel = false;
        self.waiting = None;
        let Some((down, target, still)) = self.target(x, y, dx, dy, notch, trusted) else {
            if let (true, None, Some(page)) = (
                notch && dx == 0. && dy.is_finite() && dy != 0.,
                &self.run,
                self.frame.page,
            ) {
                self.waiting = Some(Waiting {
                    x,
                    y,
                    dy,
                    at: now,
                    page_y: page.y,
                    to_y: page.to_y,
                });
            }
            // A wheel the same way during a run cannot take the page short of where
            // the run's notches send it, so the picture waits there for the page.
            // Anything else (the other way, sideways) lets the real pictures lead.
            if dx == 0.
                && dy.is_finite()
                && dy != 0.
                && self.run.as_ref().is_some_and(|run| run.down == (dy > 0.))
            {
                self.hold(now);
            } else {
                self.settle(now);
            }
            return false;
        };
        let shown = self.position(now);
        match &mut self.run {
            Some(run) if run.down == down => {
                run.glide.update(now, target, 0.);
                run.target = target;
                run.last_notch = now;
                run.still = still;
            }
            _ => {
                let Some(page) = self.frame.page else {
                    return false;
                };
                let from = shown.unwrap_or(page.y);
                let mut glide = Glide::new(from, now);
                glide.update(now, target, 0.);
                self.blend = None;
                self.shown = Some(from);
                self.run = Some(Run {
                    down,
                    glide,
                    target,
                    last_notch: now,
                    still,
                });
            }
        }
        true
    }

    /// Where a predicted notch ends and which boxes stay put, or None when in doubt.
    fn target(
        &self,
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
        notch: bool,
        trusted: bool,
    ) -> Option<(bool, f64, Vec<BrowserBox>)> {
        let frame = self.frame;
        let page = frame.page?;
        let verdict = self.verdict.as_ref()?;
        if !notch || dx != 0. || dy == 0. || !dy.is_finite() || !frame.overscan {
            return None;
        }
        if page.snap || page.locked_y || !verdict.predictable || verdict.notch_y <= 0. {
            return None;
        }
        let (width, rows) = (f64::from(frame.width), f64::from(frame.rows));
        if (verdict.x - x).abs() * width > POINTER_SLACK
            || (verdict.y - y).abs() * rows > POINTER_SLACK
        {
            return None;
        }
        let down = dy > 0.;
        if !(if down { verdict.down } else { verdict.up }) {
            return None;
        }
        // The browser adds a notch the other way to a destination no picture may show
        // yet, and a prediction easing back was wrong once already.
        if self.blend.is_some() || self.run.as_ref().is_some_and(|run| run.down != down) {
            return None;
        }
        let run = if trusted {
            verdict.run
        } else {
            BrowserWheelRun::None
        };
        let page_scrolls = match run {
            BrowserWheelRun::Page => true,
            BrowserWheelRun::None => !verdict.cancelable,
            BrowserWheelRun::Other => false,
        };
        if !page_scrolls {
            return None;
        }
        let toward = |from: f64, to: f64| if down { to - from } else { from - to };
        // A smooth scroll the other way changes course in ways not worth guessing.
        if toward(page.y, page.to_y) < -SAME {
            return None;
        }
        let base = match &self.run {
            Some(run) if run.down == down => run.target,
            _ => page.to_y,
        };
        let step = dy / NOTCH_PIXELS * verdict.notch_y;
        let target = (base + step).clamp(page.min_y, page.max_y);
        let distance = toward(page.y, target);
        // At the end of the page a notch adds nothing, which a run going there keeps.
        let same_run = self.run.as_ref().is_some_and(|run| run.down == down);
        if (toward(base, target) < SAME && !same_run) || distance < SAME {
            return None;
        }
        let sticky: &[StickyLayer] = if self.layered { &self.sticky } else { &[] };
        let still = still_boxes(verdict, sticky, down, distance, width, rows, self.layered)?;
        Some((down, target, still))
    }

    /// Where the page is drawn now, during a run or a blend.
    fn position(&self, now: f64) -> Option<f64> {
        let page = self.frame.page?;
        if let Some(blend) = &self.blend {
            return Some(page.y + blend.offset * (1. - ease((now - blend.start) / BLEND_MS)));
        }
        self.shown
    }

    /// Stop predicting further and keep what is on screen until the page passes it.
    fn hold(&mut self, now: f64) {
        let Some(shown) = self.position(now) else {
            self.settle(now);
            return;
        };
        if let Some(run) = &mut self.run {
            run.glide = Glide::new(shown, now);
            run.target = shown;
            run.last_notch = now;
        }
    }

    /// Ease back from a prediction to the real picture.
    fn settle(&mut self, now: f64) {
        let Some(run) = self.run.take() else {
            return;
        };
        let offset = match (self.shown, self.frame.page) {
            (Some(shown), Some(page)) => shown - page.y,
            _ => 0.,
        };
        self.shown = None;
        self.blend = (offset.abs() >= SAME).then_some(Blend {
            offset,
            start: now,
            still: run.still,
        });
    }

    /// What to draw at now.
    pub fn view(&mut self, now: f64) -> View {
        let frame = self.frame;
        let Some(page) = frame.page else {
            return View::default();
        };
        let (above, below) = (f64::from(frame.above), f64::from(frame.below));
        if let Some(blend) = &self.blend {
            let progress = (now - blend.start) / BLEND_MS;
            if progress >= 1. {
                self.blend = None;
                return View::default();
            }
            let offset = (blend.offset * (1. - ease(progress))).clamp(-above, below);
            return View {
                offset,
                still: blend.still.clone(),
            };
        }
        let Some(run) = &self.run else {
            return View::default();
        };
        let down = run.down;
        let ahead = |a: f64, b: f64| if down { a.max(b) } else { a.min(b) };
        let predicted = run.glide.position_at(now);
        let shown = ahead(ahead(predicted, page.y), self.shown.unwrap_or(page.y))
            .clamp(page.min_y, page.max_y);
        let offset = (shown - page.y).clamp(-above, below);
        let reached = if down {
            page.y >= run.target - SAME
        } else {
            page.y <= run.target + SAME
        };
        if reached {
            self.stop();
            return View::default();
        }
        let resting = (page.to_y - page.y).abs() < SAME;
        let late = resting && run.glide.finished(now) && now - run.last_notch > LATE_MS;
        let still = run.still.clone();
        self.shown = Some(page.y + offset);
        if late {
            self.settle(now);
            return self.view(now);
        }
        View { offset, still }
    }
}

fn ease(progress: f64) -> f64 {
    let done = progress.clamp(0., 1.);
    1. - (1. - done).powi(3)
}

/// The boxes that stay put while the picture moves, or None when one would show a
/// copy of itself or a box could stick partway through the move. Moving down, the
/// picture slides up, so only boxes on the top edge are safe; up, the bottom edge.
/// In layers, fixed boxes are surfaces that do not move, so only sticky ones count; a
/// sticky layer the engine holds is not moved either, and only stays held moving
/// toward the edge it is held at or less far than it is held.
fn still_boxes(
    verdict: &BrowserWheelVerdict,
    sticky: &[StickyLayer],
    down: bool,
    distance: f64,
    width: f64,
    rows: f64,
    layered: bool,
) -> Option<Vec<BrowserBox>> {
    let mut still = Vec::new();
    let mut area = 0.;
    let visible = |b: &BrowserBox| {
        let (left, top) = (f64::from(b.x).max(0.), f64::from(b.y).max(0.));
        let right = (f64::from(b.x) + f64::from(b.width)).min(width);
        let bottom = (f64::from(b.y) + f64::from(b.height)).min(rows);
        (right > left && bottom > top).then_some((top, bottom, (right - left) * (bottom - top)))
    };
    let leading = |top: f64, bottom: f64| {
        if down {
            top <= EDGE
        } else {
            bottom >= rows - EDGE
        }
    };
    let trailing = |top: f64, bottom: f64| {
        if down {
            bottom >= rows - EDGE
        } else {
            top <= EDGE
        }
    };
    let fixed: &[BrowserBox] = if layered { &[] } else { &verdict.fixed };
    for b in fixed {
        let Some((top, bottom, size)) = visible(b) else {
            continue;
        };
        if !leading(top, bottom) {
            return None;
        }
        still.push(*b);
        area += size;
    }
    for layer in sticky {
        let Some(held) = layer.held else {
            continue;
        };
        if visible(&layer.area).is_none() {
            continue;
        }
        let toward_edge = if down { held > 0. } else { held < 0. };
        if !toward_edge && distance > held.abs() - SAME {
            return None;
        }
    }
    let flowing = sticky
        .iter()
        .filter(|layer| layer.held.is_none())
        .map(|layer| &layer.area);
    for b in verdict.sticky.iter().chain(flowing) {
        let Some((top, bottom, size)) = visible(b) else {
            continue;
        };
        if leading(top, bottom) {
            still.push(*b);
            area += size;
        } else if trailing(top, bottom) {
            return None;
        } else {
            // In the page's flow now; it could stick to the edge it reaches.
            let reaches = if down {
                top < distance + EDGE
            } else {
                bottom > rows - distance - EDGE
            };
            if reaches {
                return None;
            }
        }
    }
    (area <= MAX_STILL_SHARE * width * rows).then_some(still)
}

#[cfg(test)]
mod tests;
