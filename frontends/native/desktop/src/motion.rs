//! The web's cubic-bezier(.22, 1, .36, 1), surface entrances and panel slides.
use crate::{settings::prefs, theme::px};
use gpui::{
    div, prelude::*, Animation, AnimationExt, AnyElement, App, Div, Element, ElementId, Hsla,
    IntoElement, MouseButton, Stateful, Window,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

pub const HOVER: Duration = Duration::from_millis(120);

pub const FAST: Duration = Duration::from_millis(150);
pub const BASE: Duration = Duration::from_millis(180);
pub const SLOW: Duration = Duration::from_millis(220);
pub const SIDEBAR: Duration = Duration::from_millis(340);

/// The mock's overlay-motion.ts: every menu, popover, dialog, sheet, tooltip and toast enters in
/// 160ms and leaves in 120ms, eased `cubicOut`.
pub const POP_ENTER: Duration = Duration::from_millis(160);
pub const POP_EXIT: Duration = Duration::from_millis(120);
/// How far a popped surface travels: up into place for one that opens upward (positive), down
/// for one that drops down (negative). The runtime picker travels 3px, toasts 8px.
pub const POP_RISE: f32 = 4.;
pub const POP_DROP: f32 = -4.;

/// Svelte's `cubicOut`, the overlay curve.
pub fn cubic_out(progress: f32) -> f32 {
    1. - (1. - progress.clamp(0., 1.)).powi(3)
}

/// CSS `ease`, used by the sidebar's label crossfade.
pub fn ease(progress: f32) -> f32 {
    bezier(progress, 0.25, 0.25, 0.1, 1.)
}

pub fn ease_out(progress: f32) -> f32 {
    bezier(progress, 0.22, 0.36, 1., 1.)
}

/// CSS `ease-out`, cubic-bezier(0, 0, .58, 1): the "+" button's sink and spring, and the switch
/// fade.
pub fn css_ease_out(progress: f32) -> f32 {
    bezier(progress, 0., 0.58, 0., 1.)
}

pub fn ease_in(progress: f32) -> f32 {
    bezier(progress, 0.4, 1., 0., 1.)
}

pub fn ease_in_out(progress: f32) -> f32 {
    bezier(progress, 0.42, 0.58, 0., 1.)
}

pub fn mix(from: Hsla, to: Hsla, progress: f32) -> Hsla {
    if from == to || progress <= 0. {
        return from;
    }
    if progress >= 1. {
        return to;
    }
    // Interpolate premultiplied sRGB so a transparent endpoint doesn't tint the fade.
    let from = gpui::Rgba::from(from);
    let to = gpui::Rgba::from(to);
    let left = from.a * (1. - progress);
    let right = to.a * progress;
    let alpha = left + right;
    if alpha == 0. {
        return gpui::transparent_black();
    }
    gpui::Rgba {
        r: (from.r * left + to.r * right) / alpha,
        g: (from.g * left + to.g * right) / alpha,
        b: (from.b * left + to.b * right) / alpha,
        a: alpha,
    }
    .into()
}

/// A stable-size progress glyph; reduced motion keeps it still.
pub fn spinner(id: impl Into<ElementId>, ink: Hsla, animated: bool) -> AnyElement {
    let icon = gpui::svg()
        .path(crate::icons::LU_LOADER)
        .size(px(14.))
        .text_color(ink);
    if animated {
        icon.with_animation(
            id,
            Animation::new(Duration::from_millis(900)).repeat(),
            |icon, progress| {
                icon.with_transformation(gpui::Transformation::rotate(gpui::percentage(progress)))
            },
        )
        .into_any_element()
    } else {
        icon.into_any_element()
    }
}

/// Content on its way, as the web's `Loading`: the one working ring (the mock's spinner.css,
/// [`crate::workspace::status_running`]) centred in the space its words would fill. `label` is the
/// words it stands for; GPUI has no screen-reader tree, so tests find it by that label.
pub fn loading(label: &'static str, theme: crate::theme::Theme) -> Div {
    div()
        .w_full()
        .min_h(px(44.))
        .flex()
        .items_center()
        .justify_center()
        .debug_selector(move || format!("loading: {label}"))
        .child(loading_mark(label, theme))
}

/// The same ring alone, where a value or one line's text goes.
pub fn loading_mark(label: &'static str, theme: crate::theme::Theme) -> AnyElement {
    crate::workspace::status_running(theme, format!("loading-{label}"))
}

/// A 6px dot that dims to 35% and back every 1.6s while something works; reduced motion keeps
/// it still.
pub fn pulse_dot(id: impl Into<ElementId>, color: Hsla, animated: bool) -> AnyElement {
    let dot = div().flex_none().size(px(6.)).rounded_full().bg(color);
    if !animated {
        return dot.into_any_element();
    }
    dot.with_animation(
        id,
        Animation::new(Duration::from_millis(1600)).repeat(),
        |dot, turn| {
            let dim = ease_in_out(if turn < 0.5 {
                turn * 2.
            } else {
                2. - turn * 2.
            });
            dot.opacity(1. - 0.65 * dim)
        },
    )
    .into_any_element()
}

/// A surface that fades in where it is, unless reduced motion is enabled.
pub fn fade<E>(id: impl Into<ElementId>, duration: Duration, surface: E) -> AnyElement
where
    E: Styled + IntoElement + 'static,
{
    if prefs::reduces_motion() {
        return surface.into_any_element();
    }
    surface
        .with_animation(
            id,
            Animation::new(duration).with_easing(ease_out),
            |surface, progress| surface.opacity(progress),
        )
        .into_any_element()
}

/// A dialog surface entering: the mock's `pop`, rising 4px into place.
pub fn rise(id: impl Into<ElementId>, _duration: Duration, surface: AnyElement) -> AnyElement {
    pop(id, POP_RISE, surface)
}

/// The mock's `in:pop`: the surface fades in over 160ms while moving `y` px into place, eased
/// `cubicOut`. GPUI can't scale a div, so the mock's 0.98 → 1 growth is left out. Reduced
/// motion shows it at once. The surface is wrapped, so it may be positioned itself.
pub fn pop(id: impl Into<ElementId>, y: f32, surface: impl IntoElement) -> AnyElement {
    let wrapper = div().relative().child(surface);
    if prefs::reduces_motion() {
        return wrapper.into_any_element();
    }
    wrapper
        .with_animation(
            id,
            Animation::new(POP_ENTER).with_easing(cubic_out),
            move |wrapper, progress| popped_style(wrapper, progress, y),
        )
        .into_any_element()
}

/// A surface at `progress` of its pop (0 = gone, 1 = in place), for surfaces a [`Presence`]
/// drives through both their entrance and their exit.
pub fn popped(surface: impl IntoElement, progress: f32, y: f32) -> Div {
    popped_style(div().relative().child(surface), progress, y)
}

fn popped_style(wrapper: Div, progress: f32, y: f32) -> Div {
    wrapper.opacity(progress).top(px(y * (1. - progress)))
}

/// A start far enough back that any pop has finished.
fn settled(now: Instant) -> Instant {
    now.checked_sub(POP_ENTER).unwrap_or(now)
}

/// Something that stays drawn while it leaves, as the mock's `out:pop` and `out:leave`: it eases
/// in over [`POP_ENTER`] and out over [`POP_EXIT`], and turning back halfway starts from where it
/// is. Reduced motion opens and closes it at once.
pub struct Presence {
    open: bool,
    from: f32,
    started: Instant,
}

impl Presence {
    pub fn new(open: bool) -> Self {
        Self {
            open,
            from: if open { 1. } else { 0. },
            started: settled(Instant::now()),
        }
    }

    fn duration(&self) -> Duration {
        if self.open {
            POP_ENTER
        } else {
            POP_EXIT
        }
    }

    fn at(&self, now: Instant) -> f32 {
        let t = now.saturating_duration_since(self.started).as_secs_f32()
            / self.duration().as_secs_f32();
        let eased = cubic_out(t);
        if self.open {
            self.from + (1. - self.from) * eased
        } else {
            self.from * (1. - eased)
        }
    }

    fn update(&mut self, open: bool, enabled: bool, now: Instant) -> Option<f32> {
        if !enabled {
            self.open = open;
            self.from = if open { 1. } else { 0. };
            self.started = settled(now);
        } else if open != self.open {
            self.from = self.at(now);
            self.open = open;
            self.started = now;
        }
        let value = self.at(now);
        (self.open || value > 0.).then_some(value)
    }

    /// How far in the surface is this frame (1 = in place), or `None` once it has left.
    pub fn draw(&mut self, open: bool, enabled: bool, window: &mut Window) -> Option<f32> {
        let now = Instant::now();
        let value = self.update(open, enabled, now);
        if value.is_some_and(|value| if self.open { value < 1. } else { value > 0. }) {
            window.request_animation_frame();
        }
        value
    }

    /// Whether it is on its way out: still drawn, but taking no clicks.
    pub fn leaving(&self) -> bool {
        !self.open
    }
}

/// An interruptible CSS-style numeric transition, also used for measured heights.
pub struct Transition {
    from: f32,
    target: f32,
    started: Instant,
    duration: Duration,
    easing: fn(f32) -> f32,
}

impl Transition {
    pub fn new(value: f32, duration: Duration) -> Self {
        Self {
            from: value,
            target: value,
            started: Instant::now(),
            duration,
            easing: ease_out,
        }
    }

    fn active(&self, now: Instant) -> bool {
        self.from != self.target && now.saturating_duration_since(self.started) < self.duration
    }

    fn at(&self, now: Instant) -> f32 {
        if !self.active(now) {
            return self.target;
        }
        let progress =
            now.saturating_duration_since(self.started).as_secs_f32() / self.duration.as_secs_f32();
        self.from + (self.target - self.from) * (self.easing)(progress)
    }

    pub fn with_easing(mut self, easing: fn(f32) -> f32) -> Self {
        self.easing = easing;
        self
    }

    fn update(&mut self, target: f32, enabled: bool, now: Instant) -> f32 {
        if !enabled {
            self.from = target;
            self.target = target;
        } else if target != self.target {
            self.from = self.at(now);
            self.target = target;
            self.started = now;
        }
        self.at(now)
    }

    pub fn draw(&mut self, target: f32, enabled: bool, window: &mut Window) -> f32 {
        let now = Instant::now();
        let value = self.update(target, enabled, now);
        self.request_frame(now, window);
        value
    }

    /// [`Self::draw`] for a CSS transition whose time depends on where it goes, such as a press
    /// that sinks slowly and springs back fast: a new target starts from where the value is now
    /// and takes `duration`.
    pub fn draw_timed(
        &mut self,
        target: f32,
        duration: Duration,
        enabled: bool,
        window: &mut Window,
    ) -> f32 {
        let now = Instant::now();
        if enabled && target != self.target {
            self.from = self.at(now);
            self.target = target;
            self.started = now;
            self.duration = duration;
        }
        self.draw(target, enabled, window)
    }

    fn request_frame(&self, now: Instant, window: &mut Window) {
        if self.active(now) {
            window.request_animation_frame();
        }
    }
}

/// Interruptible colour interpolation, including the web's `ease` label fades.
pub struct ColorTransition {
    from: Option<Hsla>,
    target: Option<Hsla>,
    progress: Transition,
}

impl ColorTransition {
    pub fn new(duration: Duration, easing: fn(f32) -> f32) -> Self {
        let mut progress = Transition::new(1., duration);
        progress.easing = easing;
        Self {
            from: None,
            target: None,
            progress,
        }
    }

    pub fn draw(&mut self, target: Hsla, enabled: bool, window: &mut Window) -> Hsla {
        let now = Instant::now();
        if self.target != Some(target) {
            self.from = Some(match (self.from, self.target) {
                (Some(from), Some(to)) => mix(from, to, self.progress.at(now)),
                _ => target,
            });
            self.target = Some(target);
            self.progress.from = 0.;
            self.progress.target = 1.;
            self.progress.started = now;
        }
        mix(
            self.from.unwrap_or(target),
            target,
            self.progress.draw(1., enabled, window),
        )
    }
}

/// Hover/press feedback without changing the control's hit region or handlers.
#[derive(IntoElement)]
pub struct Feedback {
    element: Stateful<Div>,
    normal: Hsla,
    hover: Hsla,
    pressed: Hsla,
    enabled: bool,
    foreground: Option<(Hsla, Hsla, Hsla)>,
    content: Option<Box<dyn FnOnce(Hsla, f32) -> gpui::AnyElement>>,
    pressed_scale: f32,
    hover_scale: f32,
    duration: Duration,
    easing: fn(f32) -> f32,
    children: Vec<FeedbackChild>,
    hover_listener: Option<Box<dyn Fn(&bool, &mut Window, &mut App)>>,
    focus_handle: Option<gpui::FocusHandle>,
    focus_hover: bool,
    focus_border: Option<Hsla>,
    focus_outline: Option<Hsla>,
    outline_width: f32,
    outline_offset: f32,
    outline_radius: f32,
}

enum FeedbackChild {
    Element(AnyElement),
    Colored {
        colors: (Hsla, Hsla, Hsla),
        render: Box<dyn FnOnce(Hsla) -> AnyElement>,
    },
}

impl Feedback {
    pub fn with_focus_handle(mut self, handle: &gpui::FocusHandle) -> Self {
        self.focus_handle = Some(handle.clone());
        self
    }

    /// Keyboard focus uses the same animated surface as pointer hover, without a ring.
    pub fn focus_hover(mut self) -> Self {
        self.focus_hover = true;
        self
    }

    /// A field's keyboard-only focus changes its border, never its fill.
    pub fn focus_border(mut self, color: Hsla) -> Self {
        self.focus_border = Some(color);
        self
    }

    /// Desktop buttons use a neutral 1.5px keyboard-only outline, offset by 1px.
    pub fn focus_outline(mut self, color: Hsla) -> Self {
        self.focus_outline = Some(color);
        self
    }

    /// Keep a circular trigger circular; runtime uses an inset 2px outline.
    pub fn focus_outline_style(mut self, width: f32, offset: f32, radius: f32) -> Self {
        self.outline_width = width;
        self.outline_offset = offset;
        self.outline_radius = radius;
        self
    }

    pub(crate) fn background_target(&self, hovered: bool, pressed: bool, focused: bool) -> Hsla {
        if pressed {
            self.pressed
        } else if hovered || (self.focus_hover && focused) {
            self.hover
        } else {
            self.normal
        }
    }

    pub fn on_hover(mut self, listener: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.hover_listener = Some(Box::new(listener));
        self
    }

    pub fn hover_scale(mut self, scale: f32) -> Self {
        self.hover_scale = scale;
        self
    }

    pub fn timing(mut self, duration: Duration, easing: fn(f32) -> f32) -> Self {
        self.duration = duration;
        self.easing = easing;
        self
    }

    /// Selection and open fills remain transition targets, not style overrides.
    pub fn bg(mut self, color: Hsla) -> Self {
        self.normal = color;
        self
    }

    pub fn text_color(mut self, color: Hsla) -> Self {
        if let Some(colors) = &mut self.foreground {
            colors.0 = color;
        }
        self.element = self.element.text_color(color);
        self
    }

    /// A child whose ink follows the row hover, without changing its own hit region.
    pub fn colored_child(
        mut self,
        normal: Hsla,
        hover: Hsla,
        pressed: Hsla,
        render: impl FnOnce(Hsla) -> AnyElement + 'static,
    ) -> Self {
        self.children.push(FeedbackChild::Colored {
            colors: (normal, hover, pressed),
            render: Box::new(render),
        });
        self
    }
    pub fn foreground(mut self, normal: Hsla, hover: Hsla, pressed: Hsla) -> Self {
        self.foreground = Some((normal, hover, pressed));
        self
    }

    /// Rebuild only the visual face at the CSS scale; the outer hit area stays fixed.
    pub fn face(
        mut self,
        pressed_scale: f32,
        content: impl FnOnce(Hsla, f32) -> gpui::AnyElement + 'static,
    ) -> Self {
        self.pressed_scale = pressed_scale;
        self.content = Some(Box::new(content));
        self
    }
}

pub fn feedback(
    element: Stateful<Div>,
    normal: Hsla,
    hover: Hsla,
    pressed: Hsla,
    enabled: bool,
) -> Feedback {
    Feedback {
        element,
        normal,
        hover,
        pressed,
        enabled,
        foreground: None,
        content: None,
        pressed_scale: 1.,
        hover_scale: 1.,
        duration: HOVER,
        easing: ease,
        children: Vec::new(),
        hover_listener: None,
        focus_handle: None,
        focus_hover: false,
        focus_border: None,
        focus_outline: None,
        outline_width: 1.5,
        outline_offset: 1.,
        outline_radius: 6.,
    }
}

impl gpui::InteractiveElement for Feedback {
    fn interactivity(&mut self) -> &mut gpui::Interactivity {
        self.element.interactivity()
    }
}

impl gpui::StatefulInteractiveElement for Feedback {}

impl gpui::Styled for Feedback {
    fn style(&mut self) -> &mut gpui::StyleRefinement {
        self.element.style()
    }
}

impl gpui::ParentElement for Feedback {
    fn extend(&mut self, elements: impl IntoIterator<Item = gpui::AnyElement>) {
        self.children
            .extend(elements.into_iter().map(FeedbackChild::Element));
    }
}

struct FeedbackState {
    focus: Option<gpui::FocusHandle>,
    pointer_focus: bool,
    hovered: bool,
    pressed: bool,
    background: ColorTransition,
    foreground: ColorTransition,
    scale: Transition,
    children: Vec<ColorTransition>,
}

impl RenderOnce for Feedback {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = Element::id(&self.element).expect("feedback controls have stable IDs");
        let state = window.use_keyed_state(id, cx, |_, _| FeedbackState {
            focus: None,
            pointer_focus: false,
            hovered: false,
            pressed: false,
            background: ColorTransition::new(self.duration, self.easing),
            foreground: ColorTransition::new(self.duration, self.easing),
            scale: if self.hover_scale != 1. {
                Transition::new(1., self.duration).with_easing(self.easing)
            } else {
                Transition::new(1., FAST)
            },
            children: Vec::new(),
        });
        let has_focus = self.focus_handle.is_some()
            || self.focus_hover
            || self.focus_border.is_some()
            || self.focus_outline.is_some();
        let focused = if has_focus {
            let focus = self.focus_handle.take().unwrap_or_else(|| {
                state.update(cx, |state, cx| {
                    state
                        .focus
                        .get_or_insert_with(|| cx.focus_handle().tab_index(0).tab_stop(true))
                        .clone()
                })
            });
            self.element = self.element.track_focus(&focus);
            state.update(cx, |state, _| {
                if !focus.is_focused(window) {
                    state.pointer_focus = false;
                }
                focus.is_focused(window) && !state.pointer_focus
            })
        } else {
            false
        };
        if focused {
            if let Some(color) = self.focus_border {
                self.element = self.element.border_color(color);
            }
            if let Some(color) = self.focus_outline {
                let width = self.outline_width;
                let outset = width + self.outline_offset;
                let radius = self.outline_radius + outset;
                self.element = self.element.relative().child(
                    gpui::canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            window.paint_quad(gpui::quad(
                                bounds.dilate(px(outset)),
                                px(radius),
                                gpui::transparent_black(),
                                px(width),
                                color,
                                gpui::BorderStyle::default(),
                            ));
                        },
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                );
            }
        }
        self.enabled &= !prefs::reduces_motion();
        let feedback_focused = focused && (self.focus_hover || self.focus_border.is_some());
        let (color, foreground, scale, child_colors) = state.update(cx, |state, _| {
            let target = self.background_target(state.hovered, state.pressed, focused);
            let color = state.background.draw(target, self.enabled, window);
            let foreground = self.foreground.map(|(normal, hover, pressed)| {
                let target = if state.pressed {
                    pressed
                } else if state.hovered || feedback_focused {
                    hover
                } else {
                    normal
                };
                state.foreground.draw(target, self.enabled, window)
            });
            let scale = state.scale.draw(
                if state.pressed {
                    self.pressed_scale
                } else if state.hovered {
                    self.hover_scale
                } else {
                    1.
                },
                self.enabled,
                window,
            );
            let mut child_colors = Vec::new();
            for child in &self.children {
                if let FeedbackChild::Colored {
                    colors: (normal, hover, pressed),
                    ..
                } = child
                {
                    let index = child_colors.len();
                    if state.children.len() <= index {
                        state
                            .children
                            .push(ColorTransition::new(self.duration, self.easing));
                    }
                    let target = if state.pressed {
                        *pressed
                    } else if state.hovered || feedback_focused {
                        *hover
                    } else {
                        *normal
                    };
                    child_colors.push(state.children[index].draw(target, self.enabled, window));
                }
            }
            (color, foreground, scale, child_colors)
        });
        if let Some(foreground) = foreground {
            self.element = self.element.text_color(foreground);
        }
        let mut child_colors = child_colors.into_iter();
        for child in self.children {
            self.element = self.element.child(match child {
                FeedbackChild::Element(element) => element,
                FeedbackChild::Colored { render, .. } => render(child_colors.next().unwrap()),
            });
        }
        if let Some(content) = self.content {
            self.element = self
                .element
                .child(content(foreground.unwrap_or(color), scale));
        }
        let hover = state.clone();
        let down = state.clone();
        let up = state.clone();
        let keyboard = state.clone();
        let focus_hover = has_focus;
        self.element
            .on_key_down(move |_, _, cx| {
                if focus_hover {
                    keyboard.update(cx, |state, cx| {
                        state.pointer_focus = false;
                        cx.notify();
                    });
                }
            })
            .bg(if self.pressed_scale != 1. {
                gpui::transparent_black()
            } else {
                color
            })
            .on_hover(move |hovered, window, cx| {
                hover.update(cx, |state, cx| {
                    state.hovered = *hovered;
                    if !hovered {
                        state.pressed = false;
                    }
                    cx.notify();
                });
                if let Some(listener) = &self.hover_listener {
                    listener(hovered, window, cx);
                }
            })
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                down.update(cx, |state, cx| {
                    state.pointer_focus = true;
                    state.pressed = true;
                    cx.notify();
                })
            })
            .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                up.update(cx, |state, cx| {
                    state.pressed = false;
                    cx.notify();
                })
            })
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                state.update(cx, |state, cx| {
                    state.pressed = false;
                    cx.notify();
                })
            })
    }
}

/// CSS `cubic-bezier(x1, y1, x2, y2)` at `progress`; note the argument order.
pub(crate) fn bezier(progress: f32, x1: f32, x2: f32, y1: f32, y2: f32) -> f32 {
    let progress = progress.clamp(0., 1.);
    if progress == 0. || progress == 1. {
        return progress;
    }
    let (mut low, mut high) = (0_f32, 1_f32);
    for _ in 0..20 {
        let t = (low + high) * 0.5;
        let x = 3. * (1. - t).powi(2) * t * x1 + 3. * (1. - t) * t * t * x2 + t * t * t;
        if x < progress {
            low = t;
        } else {
            high = t;
        }
    }
    let t = (low + high) * 0.5;
    3. * (1. - t).powi(2) * t * y1 + 3. * (1. - t) * t * t * y2 + t * t * t
}

pub struct Slide(Transition);

impl Slide {
    /// Shows it fully open or shut at once, so the next draw slides from there: a tab switch
    /// starts the side panel where the tab before showed it.
    pub fn jump(&mut self, open: bool) {
        let value = if open { 1. } else { 0. };
        self.0.from = value;
        self.0.target = value;
    }

    pub fn new(open: bool) -> Self {
        Self::with_duration(open, FAST)
    }

    /// A slide that takes `duration`, such as the sidebar's collapse.
    pub fn with_duration(open: bool, duration: Duration) -> Self {
        Self(Transition::new(if open { 1. } else { 0. }, duration))
    }

    pub fn draw(&mut self, open: bool, enabled: bool, window: &mut Window) -> f32 {
        let now = Instant::now();
        let value = self.update(open, enabled, now);
        self.0.request_frame(now, window);
        value
    }

    fn update(&mut self, open: bool, enabled: bool, now: Instant) -> f32 {
        self.0.update(if open { 1. } else { 0. }, enabled, now)
    }
}

/// The mock's switch-motion.ts: a tab switch glides the composer and the side panel from where
/// the tab before showed them, over 340ms eased (.22, 1, .36, 1).
pub const SWITCH: Duration = Duration::from_millis(340);
/// After a tab switch the chat around the composer fades in over 200ms, CSS ease-out.
pub const SWITCH_FADE: Duration = Duration::from_millis(200);
/// The first message glides the centred composer down to the bottom over 560ms.
pub const SEND_GLIDE: Duration = Duration::from_millis(560);
/// A project folding its chats open or shut, and Show all or Show less: 200ms.
pub const FOLD: Duration = Duration::from_millis(200);

/// The first message's glide, cubic-bezier(.32, .72, 0, 1).
pub fn send_glide_ease(progress: f32) -> f32 {
    bezier(progress, 0.32, 0., 0.72, 1.)
}

type Easing = fn(f32) -> f32;

/// What the tab on screen shows of its composer and side panel, for the next tab to start from.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Shown {
    /// The composer's top in the window; None for a tab without one.
    pub composer_top: Option<f32>,
    /// How wide the side panel shows; 0 when shut, and a page tab has none.
    pub pane_width: Option<f32>,
}

thread_local! {
    static SHOWN: Cell<Shown> = const {
        Cell::new(Shown {
            composer_top: None,
            pane_width: None,
        })
    };
    static SWITCHED: Cell<Option<Shown>> = const { Cell::new(None) };
}

/// A chat tab's side panel as it draws, this wide.
pub fn show_pane(width: f32) {
    SHOWN.with(|shown| {
        shown.set(Shown {
            pane_width: Some(width),
            ..shown.get()
        })
    });
}

fn show_composer(top: f32) {
    SHOWN.with(|shown| {
        shown.set(Shown {
            composer_top: Some(top),
            ..shown.get()
        })
    });
}

/// A page tab (Dashboard, Scheduled, an editor) on screen: no composer and no side panel.
pub fn show_page() {
    SHOWN.with(|shown| {
        shown.set(Shown {
            composer_top: None,
            pane_width: Some(0.),
        })
    });
}

/// A tab switch: the tab coming in starts from what the one going out shows now.
pub fn note_switch() {
    let shown = SHOWN.with(Cell::get);
    SWITCHED.with(|switched| switched.set(Some(shown)));
}

/// The switch the chat coming in plays, once. At start-up no tab has shown anything yet, so a
/// restored tab appears in place.
pub fn take_switch() -> Option<Shown> {
    SWITCHED
        .with(Cell::take)
        .filter(|shown| *shown != Shown::default())
}

/// Where a box was drawn last and the move it is playing back: the web's FLIP, which lays the
/// box out in its new place and draws it from the old one.
#[derive(Default)]
pub struct GlideState {
    top: Option<f32>,
    armed: Option<(f32, Duration, Easing)>,
    running: Option<(f32, Instant, Duration, Easing)>,
}

impl GlideState {
    /// The top the box was drawn at last.
    pub fn top(&self) -> Option<f32> {
        self.top
    }

    /// The next draw plays the move from from_top to wherever the box lands then.
    pub fn arm(&mut self, from_top: f32, duration: Duration, easing: Easing) {
        self.armed = Some((from_top, duration, easing));
    }

    /// How far from its laid-out top the box draws now.
    fn offset(&mut self, top: f32, now: Instant) -> f32 {
        self.top = Some(top);
        if let Some((from, duration, easing)) = self.armed.take() {
            let offset = from - top;
            self.running = (offset.abs() >= 1.).then_some((offset, now, duration, easing));
        }
        let Some((offset, started, duration, easing)) = self.running else {
            return 0.;
        };
        let progress =
            now.saturating_duration_since(started).as_secs_f32() / duration.as_secs_f32();
        if progress >= 1. {
            self.running = None;
            return 0.;
        }
        offset * (1. - easing(progress))
    }
}

/// Draws its child where it lays out, played back from where it was when its state was armed.
/// The composer's also notes where it sits, for the next tab.
pub struct Glide {
    state: Rc<RefCell<GlideState>>,
    composer: bool,
    child: AnyElement,
}

pub fn glide(state: &Rc<RefCell<GlideState>>, composer: bool, child: impl IntoElement) -> Glide {
    Glide {
        state: state.clone(),
        composer,
        child: child.into_any_element(),
    }
}

impl IntoElement for Glide {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for Glide {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui::LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<gpui::Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let top = f32::from(bounds.origin.y);
        let (offset, moving) = {
            let mut state = self.state.borrow_mut();
            let offset = state.offset(top, Instant::now());
            (offset, state.running.is_some())
        };
        if moving {
            window.request_animation_frame();
        }
        if self.composer {
            show_composer(top);
        }
        window.with_element_offset(gpui::point(gpui::px(0.), gpui::px(offset)), |window| {
            self.child.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: gpui::Bounds<gpui::Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

/// Notes its child's laid-out height, so a fold knows how tall the open content is.
struct Measured {
    height: Rc<Cell<f32>>,
    child: AnyElement,
}

impl IntoElement for Measured {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for Measured {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui::LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<gpui::Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.height.set(f32::from(bounds.size.height));
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: gpui::Bounds<gpui::Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

/// How the words of folding content show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FoldWords {
    /// Svelte's slide: they show almost at once.
    Slide,
    /// fold-rows.ts: in late on the way open, out early on the way shut, so a half-squashed
    /// row is never read.
    Rows,
}

fn fold_opacity(words: FoldWords, open: bool, progress: f32) -> f32 {
    match words {
        FoldWords::Slide => ((if open { progress } else { 1. - progress }) * 20.).min(1.),
        FoldWords::Rows if open => ((progress - 0.35) / 0.65).clamp(0., 1.),
        FoldWords::Rows => (1. - progress / 0.45).clamp(0., 1.),
    }
}

fn fold_frame(height: &Rc<Cell<f32>>, content: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .w_full()
        .flex_none()
        .child(Measured {
            height: height.clone(),
            // A flex column too: a plain block sizes to its widest row, so rows inside would
            // not span the list and their times would leave the right edge.
            child: div()
                .flex_none()
                .w_full()
                .flex()
                .flex_col()
                .child(content)
                .into_any_element(),
        })
}

/// Content at rest in its fold, open. It notes its height, so it can fold shut from it later.
pub fn folded(height: &Rc<Cell<f32>>, content: impl IntoElement) -> AnyElement {
    fold_frame(height, content).into_any_element()
}

/// Content folding open or shut over [FOLD]: clipped to its open height, as last drawn, times
/// how far open it is, and its share of the list's gap folds with it, so the rows below slide
/// with it and land where they end up.
pub fn fold(
    id: impl Into<ElementId>,
    open: bool,
    height: &Rc<Cell<f32>>,
    easing: Easing,
    words: FoldWords,
    gap: f32,
    content: impl IntoElement,
) -> AnyElement {
    let measured = height.clone();
    fold_frame(height, content)
        .overflow_hidden()
        .with_animation(
            id,
            Animation::new(FOLD).with_easing(easing),
            move |frame, progress| {
                let shown = if open { progress } else { 1. - progress };
                frame
                    .h(gpui::px(measured.get() * shown))
                    .mt(px(-gap * (1. - shown)))
                    .opacity(fold_opacity(words, open, progress))
            },
        )
        .into_any_element()
}

/// Paints its child after the rest of the window, so it shows above the rows drawn after it
/// (the web's z-index: 1), still clipped to the scroll pane it sits in: a deferred draw that
/// keeps the clip it was placed under. It lays out in place.
pub fn over(child: impl IntoElement) -> Over {
    let clip = Rc::new(RefCell::new(None));
    Over {
        clip: clip.clone(),
        child: Some(
            Clipped {
                clip,
                child: child.into_any_element(),
            }
            .into_any_element(),
        ),
    }
}

type Clip = Rc<RefCell<Option<gpui::Bounds<gpui::Pixels>>>>;

pub struct Over {
    clip: Clip,
    child: Option<AnyElement>,
}

impl IntoElement for Over {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for Over {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui::LayoutId, ()) {
        let child = self.child.as_mut().expect("an over element lays out once");
        (child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: gpui::Bounds<gpui::Pixels>,
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) {
        *self.clip.borrow_mut() = Some(window.content_mask().bounds);
        if let Some(child) = self.child.take() {
            let offset = window.element_offset();
            window.defer_draw(child, offset, 1);
        }
    }

    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: gpui::Bounds<gpui::Pixels>,
        _: &mut (),
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }
}

/// The deferred child of [over], drawn inside the clip it was placed under.
struct Clipped {
    clip: Clip,
    child: AnyElement,
}

impl IntoElement for Clipped {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for Clipped {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui::LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: gpui::Bounds<gpui::Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let mask = self
            .clip
            .borrow()
            .clone()
            .map(|bounds| gpui::ContentMask { bounds });
        window.with_content_mask(mask, |window| self.child.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: gpui::Bounds<gpui::Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let mask = self
            .clip
            .borrow()
            .clone()
            .map(|bounds| gpui::ContentMask { bounds });
        window.with_content_mask(mask, |window| self.child.paint(window, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_glide_plays_the_move_back_and_ends_in_place() {
        let mut state = GlideState::default();
        let start = Instant::now();
        assert_eq!(state.offset(500., start), 0.);
        state.arm(500., SEND_GLIDE, send_glide_ease);
        assert_eq!(state.offset(800., start), -300.);
        let middle = state.offset(800., start + SEND_GLIDE / 2);
        assert!(middle > -300. && middle < 0.);
        assert_eq!(state.offset(800., start + SEND_GLIDE), 0.);
        assert_eq!(state.top(), Some(800.));
        // Less than a pixel to go is no move.
        state.arm(800.5, SWITCH, ease_out);
        assert_eq!(state.offset(800., start), 0.);
    }

    #[test]
    fn a_switch_starts_from_what_the_tab_before_showed_and_start_up_has_none() {
        assert_eq!(take_switch(), None);
        note_switch();
        assert_eq!(take_switch(), None, "nothing was shown yet");
        show_pane(361.);
        show_composer(420.);
        note_switch();
        show_page();
        assert_eq!(
            take_switch(),
            Some(Shown {
                composer_top: Some(420.),
                pane_width: Some(361.)
            })
        );
        assert_eq!(take_switch(), None, "a switch plays once");
    }

    #[test]
    fn folding_rows_show_their_words_late_open_and_drop_them_early_shut() {
        assert_eq!(fold_opacity(FoldWords::Rows, true, 0.3), 0.);
        assert_eq!(fold_opacity(FoldWords::Rows, true, 1.), 1.);
        assert_eq!(fold_opacity(FoldWords::Rows, false, 0.5), 0.);
        assert!(fold_opacity(FoldWords::Slide, true, 0.1) == 1.);
    }

    #[test]
    fn presence_enters_in_160ms_leaves_in_120ms_and_turns_back_in_place() {
        let mut presence = Presence::new(false);
        let start = Instant::now();
        assert_eq!(presence.update(false, true, start), None);
        assert_eq!(presence.update(true, true, start), Some(0.));
        let middle = presence.update(true, true, start + POP_ENTER / 2).unwrap();
        assert!(middle > 0.5 && middle < 1.);
        assert_eq!(
            presence.update(false, true, start + POP_ENTER / 2),
            Some(middle)
        );
        assert!(presence.leaving());
        let later = start + POP_ENTER / 2 + POP_EXIT;
        assert_eq!(presence.update(false, true, later), None);
        assert_eq!(presence.update(true, false, later), Some(1.));
        assert_eq!(presence.update(false, false, later), None);
        assert_eq!(cubic_out(0.5), 0.875);
    }

    #[test]
    fn hover_feedback_uses_120ms_css_ease() {
        let color = gpui::transparent_black();
        let helper = feedback(div().id("hover-test"), color, color, color, true);
        assert_eq!(helper.duration, Duration::from_millis(120));
        assert!(((helper.easing)(0.5) - 0.8024).abs() < 0.001);
    }

    #[test]
    fn runtime_focus_outline_is_inset_and_follows_the_pill() {
        let color = gpui::transparent_black();
        let helper = feedback(div().id("runtime-focus"), color, color, color, true)
            .focus_outline(color)
            .focus_outline_style(2., -2., 14.);
        assert_eq!(
            (
                helper.outline_width,
                helper.outline_offset,
                helper.outline_radius
            ),
            (2., -2., 14.)
        );
        assert_eq!(helper.background_target(false, false, true), color);
    }

    #[test]
    fn highlighted_fill_is_a_feedback_transition_target() {
        let normal = gpui::transparent_black();
        let hover = gpui::hsla(0., 0., 1., 1.);
        let row = feedback(div().id("highlight-test"), normal, hover, hover, true);
        let row = Feedback::bg(row, hover);
        assert_eq!(row.background_target(false, false, false), hover);
    }

    #[test]
    fn keyboard_focus_uses_the_hover_transition_target() {
        let normal = gpui::transparent_black();
        let hover = gpui::hsla(0., 0., 1., 1.);
        let helper = feedback(div().id("focus-test"), normal, hover, hover, true).focus_hover();
        assert_eq!(helper.background_target(false, false, true), hover);
        assert_eq!(helper.background_target(false, false, false), normal);
    }

    #[test]
    fn reduced_motion_finishes_feedback_without_animation() {
        let mut progress = Transition::new(0., HOVER).with_easing(ease);
        let now = progress.started;
        assert_eq!(progress.update(1., false, now), 1.);
        assert_eq!(progress.update(0., false, now), 0.);
        assert_eq!(progress.from, progress.target);
    }

    #[test]
    fn web_curve_has_exact_endpoints_and_moves_quickly_then_slows() {
        assert_eq!(ease_out(0.), 0.);
        assert_eq!(ease_out(1.), 1.);
        assert!((ease_out(0.5) - 0.9614).abs() < 0.001);
        assert!(ease_out(0.25) < ease_out(0.5));
    }

    #[test]
    fn shell_scale_and_track_use_the_web_durations_and_reverse_in_place() {
        for (from, target, duration) in [(1., 0.94, FAST), (0., 2., SIDEBAR)] {
            let mut transition = Transition::new(from, duration);
            transition.target = target;
            let halfway = transition.started + duration / 2;
            let value = transition.at(halfway);
            assert!((value - (from + (target - from) * ease_out(0.5))).abs() < 0.0001);
            transition.from = value;
            transition.target = from;
            transition.started = halfway;
            assert_eq!(transition.at(halfway), value);
            assert_eq!(transition.at(halfway + duration), from);
        }
        assert_eq!(FAST, Duration::from_millis(150));
        assert_eq!(SIDEBAR, Duration::from_millis(340));
    }

    #[test]
    fn sidebar_label_uses_css_ease_not_the_panel_curve() {
        assert_eq!(SLOW, Duration::from_millis(220));
        assert_eq!(ease(0.), 0.);
        assert_eq!(ease(1.), 1.);
        assert!((ease(0.5) - 0.8024).abs() < 0.001);
        assert!(ease(0.5) < ease_out(0.5));
    }

    #[test]
    fn web_exit_curve_has_exact_endpoints_and_accelerates() {
        assert_eq!(ease_in(0.), 0.);
        assert_eq!(ease_in(1.), 1.);
        assert!((ease_in(0.5) - 0.3248).abs() < 0.001);
        assert!(ease_in(0.25) < ease_in(0.5));
    }

    #[test]
    fn slide_reverses_without_jumping_and_reduced_motion_finishes_immediately() {
        let mut slide = Slide::new(false);
        let start = slide.0.started;
        assert_eq!(slide.update(true, true, start), 0.);
        let middle = start + FAST / 2;
        let before = slide.update(true, true, middle);
        assert!(before > 0.9 && before < 1.);
        assert_eq!(slide.update(false, true, middle), before);
        assert_eq!(slide.update(false, true, middle + FAST), 0.);
        assert_eq!(slide.update(true, false, middle + FAST), 1.);
        assert_eq!(slide.update(false, false, middle + FAST), 0.);
    }

    #[test]
    fn right_panel_opens_and_closes_in_340ms_or_immediately_without_motion() {
        assert_eq!(SIDEBAR, Duration::from_millis(340));
        for open in [true, false] {
            let mut slide = Slide::with_duration(!open, SIDEBAR);
            let start = slide.0.started;
            let target = if open { 1. } else { 0. };
            let from = slide.update(open, true, start);
            assert_eq!(
                slide.update(open, true, start + SIDEBAR / 2),
                from + (target - from) * ease_out(0.5)
            );
            assert_ne!(
                slide.update(open, true, start + Duration::from_millis(330)),
                target
            );
            assert_eq!(slide.update(open, true, start + SIDEBAR), target);
            assert_eq!(slide.update(!open, false, start + SIDEBAR), from);
        }
    }

    #[test]
    fn main_panels_slide_in_340ms_and_jump_without_motion() {
        let mut panel = Transition::new(0., SIDEBAR).with_easing(ease_out);
        let start = panel.started;
        assert_eq!(panel.update(1., true, start), 0.);
        assert_eq!(panel.at(start + SIDEBAR / 2), ease_out(0.5));
        assert_eq!(panel.update(0., true, start + SIDEBAR), 1.);
        assert_eq!(panel.at(start + SIDEBAR * 2), 0.);
        assert_eq!(panel.update(1., false, start + SIDEBAR * 2), 1.);
        assert_eq!(panel.update(0., false, start + SIDEBAR * 2), 0.);
    }

    #[test]
    fn sidebar_collapse_takes_the_shell_duration() {
        let mut slide = Slide::with_duration(true, SIDEBAR);
        let start = slide.0.started;
        assert_eq!(slide.update(false, true, start), 1.);
        let partway = slide.update(false, true, start + FAST);
        assert!(partway > 0. && partway < 0.5);
        assert_eq!(slide.update(false, true, start + SIDEBAR), 0.);
    }
}
