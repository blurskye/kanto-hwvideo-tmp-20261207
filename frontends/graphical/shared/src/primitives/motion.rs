//! Shared motion: enter/leave presence, the height disclosure, and the geometry
//! used by source-anchored presentation and image manipulation.
use dioxus::prelude::*;

/// The wait between frames of motion Rust drives itself, about 60 a second.
pub(crate) const FRAME: std::time::Duration = std::time::Duration::from_millis(16);

/// Wall-clock milliseconds, for timing frames.
pub(crate) fn clock_ms() -> f64 {
    crate::platform::clock::now_nanos() as f64 / 1_000_000.0
}

/// Ease-out cubic of a glide's progress from 0 to 1.
pub(crate) fn ease_out(progress: f64) -> f64 {
    1.0 - (1.0 - progress.clamp(0.0, 1.0)).powi(3)
}

/// Where an element is in its enter/leave timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Presence {
    Hidden,
    Entering,
    Shown,
    Leaving,
}
impl Presence {
    /// Whether the element is still in the DOM, including during its exit.
    pub fn mounted(self) -> bool {
        self != Self::Hidden
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hidden => "hidden",
            Self::Entering => "entering",
            Self::Shown => "shown",
            Self::Leaving => "leaving",
        }
    }
    /// The phase an `open` change moves to from the stored phase. Opening while
    /// leaving reverses in place; closing while entering leaves from there.
    fn toward(self, open: bool) -> Self {
        match (open, self) {
            (true, Self::Hidden) => Self::Entering,
            (true, Self::Leaving) => Self::Shown,
            (false, Self::Shown | Self::Entering) => Self::Leaving,
            (_, phase) => phase,
        }
    }
}

/// Keeps a closing element mounted until its CSS exit ends. Reopening during
/// the exit keeps the same nodes, so the CSS transition reverses in place.
/// Reduced motion settles immediately.
pub(crate) fn use_presence(open: bool) -> Presence {
    let reduced = crate::features::appearance::motion_reduced();
    let mut phase = use_signal(|| {
        if open {
            Presence::Shown
        } else {
            Presence::Hidden
        }
    });
    use_resource(use_reactive!(|open, reduced| async move {
        let settled = if open {
            Presence::Shown
        } else {
            Presence::Hidden
        };
        let start = if reduced {
            settled
        } else {
            phase.peek().toward(open)
        };
        if *phase.peek() != start {
            phase.set(start);
        }
        if start != settled {
            futures_timer::Delay::new(crate::features::appearance::MOTION_EXIT).await;
            phase.set(settled);
        }
    }));
    if reduced {
        return if open {
            Presence::Shown
        } else {
            Presence::Hidden
        };
    }
    phase().toward(open)
}

/// Grows content open from zero height and shrinks it closed again. Closed
/// content is unmounted; leaving content stays inert until its exit ends.
#[component]
pub(crate) fn Collapse(
    open: bool,
    #[props(default)] class: &'static str,
    children: Element,
) -> Element {
    let presence = use_presence(open);
    if !presence.mounted() {
        return rsx! {};
    }
    rsx! {
        div { class: "kanto-collapse {class}", "data-phase": presence.as_str(),
            inert: (!open).then_some("true"), aria_hidden: (!open).then_some("true"),
            div { class: "kanto-collapse-body", {children} }
        }
    }
}

/// Keeps the last open value while its content plays the exit, for content
/// that reads live state itself. Pair it with `Presented`.
pub(crate) fn use_retained<T: Clone + 'static>(current: Option<T>) -> Option<T> {
    let presence = use_presence(current.is_some());
    let memory = use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(None::<T>)));
    if current.is_some() {
        memory.borrow_mut().clone_from(&current);
    } else if !presence.mounted() {
        memory.borrow_mut().take();
    }
    current.or_else(|| memory.borrow().clone())
}

/// Set while the surrounding presented content is on its way out. A leaving
/// dialog gives up modal focus at once, so the page beneath works again
/// during the exit.
#[derive(Clone, Copy)]
pub(crate) struct Exit(pub(crate) Memo<bool>);

/// Mounts overlay content for its whole enter/leave timeline. Closing keeps
/// the last open children on screen, inert and hidden from assistive tech,
/// without modal focus or Back, until the exit ends; reopening reverses in
/// place. The wrapper adds no box of its own.
#[component]
pub(crate) fn Presented(open: bool, children: Element) -> Element {
    let presence = use_presence(open);
    let leaving = use_memo(use_reactive!(|open| !open));
    use_context_provider(|| Exit(leaving));
    let last = use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(None::<Element>)));
    if open {
        *last.borrow_mut() = Some(children.clone());
    } else if !presence.mounted() {
        last.borrow_mut().take();
        return rsx! {};
    }
    let content = if open {
        children
    } else {
        last.borrow().clone().unwrap_or(children)
    };
    rsx! {
        crate::primitives::controls::Div { class: "kanto-presence", "data-phase": presence.as_str(),
            inert: if open { None } else { Some("") }, aria_hidden: (!open).then_some("true"),
            {content}
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}
impl Rect {
    pub fn valid(self) -> bool {
        [self.x, self.y, self.w, self.h]
            .iter()
            .all(|v| v.is_finite())
            && self.w > 0.0
            && self.h > 0.0
    }
    pub fn center(self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
    pub fn fit(self, aspect: f64) -> Self {
        let w = self.w.min(self.h * aspect);
        let h = w / aspect;
        Self {
            x: self.x + (self.w - w) / 2.0,
            y: self.y + (self.h - h) / 2.0,
            w,
            h,
        }
    }
    /// Uniform cover preserves pixels; the inset crops to the source thumbnail.
    pub fn source_style(self, source: Option<Self>, scale: f64) -> String {
        let Some(source) = source.filter(|r| r.valid()) else {
            return "--source-x:0px;--source-y:0px;--source-scale:.96;--source-clip:inset(0 round 0px);".into();
        };
        let ratio = (source.w / self.w).max(source.h / self.h);
        let (x, y) = self.center();
        let (sx, sy) = source.center();
        let crop_x = ((1.0 - source.w / (self.w * ratio)) * 50.0).max(0.0);
        let crop_y = ((1.0 - source.h / (self.h * ratio)) * 50.0).max(0.0);
        format!("--source-x:{}px;--source-y:{}px;--source-scale:{ratio};--source-clip:inset({crop_y}% {crop_x}% round {}px);",(sx-x)/scale,(sy-y)/scale,12.0/ratio/scale)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Zoom {
    pub scale: f64,
    pub x: f64,
    pub y: f64,
    pub dragged: bool,
    pub image: (f64, f64),
    pub viewport: (f64, f64),
    points: Vec<(i32, f64, f64)>,
}
impl Default for Zoom {
    fn default() -> Self {
        Self {
            scale: 1.0,
            x: 0.0,
            y: 0.0,
            dragged: false,
            image: (1.0, 1.0),
            viewport: (1.0, 1.0),
            points: Vec::new(),
        }
    }
}
impl Zoom {
    pub fn tracking(&self) -> bool {
        !self.points.is_empty()
    }
    pub fn fit(&mut self) {
        self.scale = 1.0;
        self.x = 0.0;
        self.y = 0.0;
    }
    pub fn bound(&mut self) {
        let x = ((self.image.0 * self.scale - self.viewport.0) / 2.0).max(0.0);
        let y = ((self.image.1 * self.scale - self.viewport.1) / 2.0).max(0.0);
        self.x = self.x.clamp(-x, x);
        self.y = self.y.clamp(-y, y);
    }
    pub fn around(&mut self, scale: f64, x: f64, y: f64) {
        if self.scale_around(scale, x, y) {
            self.bound();
        }
    }

    fn scale_around(&mut self, scale: f64, x: f64, y: f64) -> bool {
        if ![scale, x, y].iter().all(|v| v.is_finite()) {
            return false;
        }
        let next = scale.clamp(1.0, 8.0);
        let ratio = next / self.scale;
        self.x = x + (self.x - x) * ratio;
        self.y = y + (self.y - y) * ratio;
        self.scale = next;
        true
    }

    pub fn down(&mut self, id: i32, x: f64, y: f64) {
        if self.points.is_empty() {
            self.dragged = false;
        }
        if x.is_finite()
            && y.is_finite()
            && self.points.len() < 2
            && !self.points.iter().any(|p| p.0 == id)
        {
            self.points.push((id, x, y));
        }
    }
    pub fn up(&mut self, id: i32) {
        self.points.retain(|p| p.0 != id);
    }
    pub fn cancel(&mut self) {
        self.points.clear();
    }
    pub fn moved(&mut self, id: i32, x: f64, y: f64) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        let Some(index) = self.points.iter().position(|p| p.0 == id) else {
            return;
        };
        let before = self.points.clone();
        self.dragged |= (before[index].1 - x).abs() + (before[index].2 - y).abs() > 0.5;
        self.points[index] = (id, x, y);
        if before.len() == 2 {
            let distance = |p: &[(i32, f64, f64)]| (p[0].1 - p[1].1).hypot(p[0].2 - p[1].2);
            let center = |p: &[(i32, f64, f64)]| ((p[0].1 + p[1].1) / 2.0, (p[0].2 + p[1].2) / 2.0);
            let d = distance(&before);
            let (cx, cy) = center(&before);
            let (nx, ny) = center(&self.points);
            if d > 1.0 {
                self.scale_around(self.scale * distance(&self.points) / d, cx, cy);
            }
            self.x += nx - cx;
            self.y += ny - cy;
        } else {
            self.x += x - before[index].1;
            self.y += y - before[index].2;
        }
        self.bound();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pinch_pan_cancel_and_bounds_preserve_finger_anchor() {
        let mut z = Zoom {
            image: (400.0, 400.0),
            viewport: (400.0, 400.0),
            ..Zoom::default()
        };
        z.around(2.0, 50.0, 0.0);
        assert_eq!((z.scale, z.x), (2.0, -50.0));
        z.fit();
        z.down(1, -50.0, 0.0);
        z.down(2, 50.0, 0.0);
        z.moved(2, 150.0, 0.0);
        assert_eq!(z.scale, 2.0);
        assert_eq!(z.x, 50.0);
        z.up(2);
        z.moved(1, 5000.0, 0.0);
        assert_eq!(z.x, 200.0);
        z.cancel();
        z.moved(1, 0.0, 0.0);
        assert_eq!(z.x, 200.0);
        z.around(f64::NAN, 0.0, 0.0);
        assert_eq!(z.scale, 2.0);
        z.fit();
        assert_eq!((z.scale, z.x, z.y), (1.0, 0.0, 0.0));
    }
    #[test]
    fn cover_crop_and_fit_are_scale_safe() {
        let area = Rect {
            x: 0.0,
            y: 50.0,
            w: 400.0,
            h: 600.0,
        };
        let image = area.fit(2.0);
        assert_eq!(
            image,
            Rect {
                x: 0.0,
                y: 250.0,
                w: 400.0,
                h: 200.0
            }
        );
        let style = image.source_style(
            Some(Rect {
                x: 20.0,
                y: 30.0,
                w: 100.0,
                h: 100.0,
            }),
            1.25,
        );
        assert!(style.contains("--source-scale:0.5"));
        assert!(style.contains("inset(0% 25%"));
    }
}

#[cfg(test)]
mod presence_tests {
    use super::*;
    use crate::features::appearance::{DeviceAppearance, Motion};
    type Control = std::rc::Rc<std::cell::RefCell<Option<(Signal<bool>, ScopeId)>>>;

    /// Renders a Collapse and returns its HTML after the first render and after
    /// each later `open` value. Timers are never polled, so this is the state a
    /// user sees in the frame right after each change.
    fn frames(motion: Option<Motion>, initial: bool, steps: &[bool]) -> Vec<String> {
        let control: Control = Default::default();
        let mut dom = VirtualDom::new_with_props(
            |(control, motion, initial): (Control, Option<Motion>, bool)| {
                if let Some(motion) = motion {
                    crate::features::appearance::provide_fixed(DeviceAppearance {
                        motion,
                        ..Default::default()
                    });
                }
                let open = use_signal(|| initial);
                use_hook(|| *control.borrow_mut() = Some((open, dioxus::core::current_scope_id())));
                rsx! { Collapse { open: open(), p { "tool details" } } }
            },
            (control.clone(), motion, initial),
        );
        dom.rebuild_in_place();
        let mut html = vec![dioxus::ssr::render(&dom)];
        let (mut open, owner) = control.borrow().unwrap();
        for step in steps {
            dom.in_scope(owner, || open.set(*step));
            dom.render_immediate_to_vec();
            html.push(dioxus::ssr::render(&dom));
        }
        html
    }

    #[test]
    fn closing_keeps_content_inert_until_its_exit_and_reopening_reverses() {
        let html = frames(Some(Motion::Off), true, &[false, true]);
        // Already-open content on first mount never plays an entrance.
        assert!(
            html[0].contains("data-phase=\"shown\"") && html[0].contains("tool details"),
            "{}",
            html[0]
        );
        assert!(
            html[1].contains("data-phase=\"leaving\"") && html[1].contains("tool details"),
            "{}",
            html[1]
        );
        assert!(html[1].contains("inert"), "{}", html[1]);
        // Same nodes, back to shown: the CSS transition runs backwards.
        assert!(
            html[2].contains("data-phase=\"shown\"") && !html[2].contains("inert"),
            "{}",
            html[2]
        );
        let opening = frames(Some(Motion::Off), false, &[true]);
        assert!(!opening[0].contains("tool details"), "{}", opening[0]);
        assert!(
            opening[1].contains("data-phase=\"entering\""),
            "{}",
            opening[1]
        );
    }

    #[test]
    fn reduced_motion_opens_and_closes_without_a_timeline() {
        for motion in [Some(Motion::On), None] {
            let html = frames(motion, false, &[true, false]);
            assert!(
                html[1].contains("data-phase=\"shown\""),
                "{motion:?}: {}",
                html[1]
            );
            assert!(!html[2].contains("tool details"), "{motion:?}: {}", html[2]);
        }
    }

    /// A dialog closed by clearing its state stays on screen through its exit,
    /// inert and no longer modal, and comes back as the same dialog if reopened.
    #[test]
    fn presented_dialog_keeps_its_last_content_but_gives_up_focus_while_leaving() {
        let control: Control = Default::default();
        let mut dom = VirtualDom::new_with_props(
            |control: Control| {
                crate::primitives::focus::provide();
                crate::features::appearance::provide_fixed(DeviceAppearance {
                    motion: Motion::Off,
                    ..Default::default()
                });
                let open = use_signal(|| true);
                use_hook(|| *control.borrow_mut() = Some((open, dioxus::core::current_scope_id())));
                rsx! {
                    Presented { open: open(),
                        if open() {
                            crate::primitives::controls::Section { role: "dialog", aria_modal: "true", "Discard edits?" }
                        }
                    }
                }
            },
            control.clone(),
        );
        dom.rebuild_in_place();
        let (mut open, owner) = control.borrow().unwrap();
        let mut frame = |value: bool| {
            dom.in_scope(owner, || open.set(value));
            dom.render_immediate_to_vec();
            dioxus::ssr::render(&dom)
        };
        let leaving = frame(false);
        assert!(leaving.contains("Discard edits?"), "{leaving}");
        assert!(
            leaving.contains("data-phase=\"leaving\"") && leaving.contains("inert"),
            "{leaving}"
        );
        // A modal dialog takes tabindex=-1; the leaving copy is not modal.
        assert!(!leaving.contains("tabindex"), "{leaving}");
        let reopened = frame(true);
        assert!(
            reopened.contains("data-phase=\"shown\"") && !reopened.contains("inert"),
            "{reopened}"
        );
        assert!(reopened.contains("tabindex=\"-1\""), "{reopened}");
    }

    #[test]
    fn interrupted_phases_reverse_from_where_they_are() {
        use Presence::*;
        assert_eq!(Hidden.toward(true), Entering);
        assert_eq!(Entering.toward(false), Leaving);
        assert_eq!(Leaving.toward(true), Shown);
        assert_eq!(Shown.toward(false), Leaving);
        assert_eq!(Hidden.toward(false), Hidden);
        assert_eq!(Shown.toward(true), Shown);
    }
}
