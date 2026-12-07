//! Moving keyboard focus between the parts of the screen by where they sit, the way Neovim moves
//! between windows (mock navigation/panes.ts). Each pane registers its box as it draws; Ctrl+h,
//! j, k and l pick the next one from those boxes, so it keeps working however the sidebar, the
//! panel and the terminal below the code are arranged. Left and right skip a [Kind::Stack] pane,
//! and treat a [Kind::Span] pane as filling its [column]: going sideways into a chat lands on its
//! composer. A pane that holds other panes is only their frame and is never a target.
use gpui::{
    AnyElement, App, Bounds, Element, ElementId, FocusHandle, Hsla, IntoElement, Pixels, Window,
    WindowId,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Down,
    Up,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Plain,
    /// Reached only up and down (the transcript, above its composer).
    Stack,
    /// Sideways, as wide and tall as the column it sits in.
    Span,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Rect {
    fn of(bounds: Bounds<Pixels>) -> Self {
        Self {
            left: f32::from(bounds.origin.x),
            top: f32::from(bounds.origin.y),
            right: f32::from(bounds.origin.x + bounds.size.width),
            bottom: f32::from(bounds.origin.y + bounds.size.height),
        }
    }

    fn area(self) -> f32 {
        (self.right - self.left) * (self.bottom - self.top)
    }
}

const SLOP: f32 = 2.;

/// The pane in a direction: one crossing the line from the cursor wins, then the closest.
pub fn next_pane(
    panes: &[Rect],
    from: Rect,
    point: (f32, f32),
    direction: Direction,
) -> Option<usize> {
    let across = matches!(direction, Direction::Left | Direction::Right);
    let gap = |pane: &Rect| match direction {
        Direction::Left => from.left - pane.right,
        Direction::Right => pane.left - from.right,
        Direction::Up => from.top - pane.bottom,
        Direction::Down => pane.top - from.bottom,
    };
    // How far the pane is from the cursor's row (or column); 0 when it crosses it.
    let off = |pane: &Rect| {
        let (start, end, at) = if across {
            (pane.top, pane.bottom, point.1)
        } else {
            (pane.left, pane.right, point.0)
        };
        if at < start {
            start - at
        } else if at > end {
            at - end
        } else {
            0.
        }
    };
    panes
        .iter()
        .enumerate()
        .filter(|(_, pane)| gap(pane) >= -SLOP)
        .min_by(|(_, a), (_, b)| off(a).total_cmp(&off(b)).then(gap(a).total_cmp(&gap(b))))
        .map(|(index, _)| index)
}

type Holds = Rc<dyn Fn(&Window, &App) -> bool>;
type Entry = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub struct Pane {
    /// Whether keyboard focus is in the pane.
    holds: Holds,
    /// What to focus when coming in, without an entry or a remembered spot.
    home: Option<FocusHandle>,
    /// What to focus when coming in, always (the composer's text box).
    entry: Option<Entry>,
    kind: Kind,
}

#[derive(Clone)]
struct Placed {
    window: WindowId,
    pane: Rc<Pane>,
    bounds: Rect,
    span: Option<Rect>,
    depth: usize,
    holds_panes: bool,
}

thread_local! {
    static PLACED: RefCell<Vec<Placed>> = const { RefCell::new(Vec::new()) };
    static OPEN: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    static SPANS: RefCell<Vec<Rect>> = const { RefCell::new(Vec::new()) };
    /// Where each pane was left, so coming back lands in the same place.
    static LEFT: RefCell<Vec<(FocusHandle, FocusHandle)>> = const { RefCell::new(Vec::new()) };
    /// Whether the keyboard moved focus last, which shows the ring on the pane it is in.
    static KEYBOARD: Cell<bool> = const { Cell::new(false) };
}

/// The window draws again: the panes register afresh.
pub fn begin_frame(window: &Window) {
    let id = window.window_handle().window_id();
    PLACED.with(|placed| placed.borrow_mut().retain(|pane| pane.window != id));
    OPEN.with(|open| open.borrow_mut().clear());
    SPANS.with(|spans| spans.borrow_mut().clear());
}

/// A press of the mouse puts the keyboard's ring away.
pub fn pointer() {
    KEYBOARD.with(|keyboard| keyboard.set(false));
}

/// The pane keyboard focus is in: the innermost one that holds it.
fn current(placed: &[Placed], window: &Window, cx: &App) -> Option<usize> {
    placed
        .iter()
        .enumerate()
        .filter(|(_, pane)| (pane.pane.holds)(window, cx))
        .max_by(|(_, a), (_, b)| {
            a.depth
                .cmp(&b.depth)
                .then(b.bounds.area().total_cmp(&a.bounds.area()))
        })
        .map(|(index, _)| index)
}

fn placed_in(window: &Window) -> Vec<Placed> {
    let id = window.window_handle().window_id();
    PLACED.with(|placed| {
        placed
            .borrow()
            .iter()
            .filter(|pane| pane.window == id)
            .cloned()
            .collect()
    })
}

/// Moves keyboard focus to the pane in `direction`. False when focus is in no pane or no pane
/// lies that way, so the caller can fall back.
pub fn move_focus(direction: Direction, window: &mut Window, cx: &mut App) -> bool {
    let placed = placed_in(window);
    let Some(at) = current(&placed, window, cx) else {
        return false;
    };
    let from = placed[at].bounds;
    if let (Some(home), Some(spot)) = (placed[at].pane.home.clone(), window.focused(cx)) {
        LEFT.with(|left| {
            let mut left = left.borrow_mut();
            left.retain(|(pane, _)| *pane != home);
            left.push((home, spot));
        });
    }
    let point = ((from.left + from.right) / 2., (from.top + from.bottom) / 2.);
    let sideways = matches!(direction, Direction::Left | Direction::Right);
    let targets: Vec<(usize, Rect)> = placed
        .iter()
        .enumerate()
        .filter(|(index, pane)| {
            *index != at && !pane.holds_panes && !(sideways && pane.pane.kind == Kind::Stack)
        })
        .map(|(index, pane)| {
            let span = pane
                .span
                .filter(|_| sideways && pane.pane.kind == Kind::Span);
            (index, span.unwrap_or(pane.bounds))
        })
        .collect();
    let boxes: Vec<Rect> = targets.iter().map(|(_, rect)| *rect).collect();
    let Some(next) = next_pane(&boxes, from, point, direction) else {
        return false;
    };
    KEYBOARD.with(|keyboard| keyboard.set(true));
    enter(&placed[targets[next].0].pane, window, cx);
    window.refresh();
    true
}

fn enter(pane: &Pane, window: &mut Window, cx: &mut App) {
    if let Some(entry) = &pane.entry {
        entry(window, cx);
        return;
    }
    let Some(home) = &pane.home else {
        return;
    };
    let spot = LEFT.with(|left| {
        left.borrow()
            .iter()
            .find(|(pane, spot)| pane == home && home.contains(spot, window))
            .map(|(_, spot)| spot.clone())
    });
    window.focus(spot.as_ref().unwrap_or(home));
}

/// A pane that holds focus while `focus` or anything inside it has it.
pub fn region(focus: &FocusHandle, kind: Kind, accent: Hsla, child: impl IntoElement) -> Region {
    let within = focus.clone();
    Region::new(
        Pane {
            holds: Rc::new(move |window, cx| within.contains_focused(window, cx)),
            home: Some(focus.clone()),
            entry: None,
            kind,
        },
        accent,
        child,
    )
}

/// A pane that holds focus only while `focus` itself has it, not the panes drawn inside it.
pub fn exact_region(focus: &FocusHandle, accent: Hsla, child: impl IntoElement) -> Region {
    let exact = focus.clone();
    Region::new(
        Pane {
            holds: Rc::new(move |window, _| exact.is_focused(window)),
            home: Some(focus.clone()),
            entry: None,
            kind: Kind::Plain,
        },
        accent,
        child,
    )
}

/// A pane whose focus lives in another view: `holds` tells, `entry` focuses it.
pub fn view_region(
    holds: impl Fn(&Window, &App) -> bool + 'static,
    entry: impl Fn(&mut Window, &mut App) + 'static,
    kind: Kind,
    accent: Hsla,
    child: impl IntoElement,
) -> Region {
    Region::new(
        Pane {
            holds: Rc::new(holds),
            home: None,
            entry: Some(Rc::new(entry)),
            kind,
        },
        accent,
        child,
    )
}

pub struct Region {
    pane: Pane,
    accent: Hsla,
    child: AnyElement,
}

impl Region {
    fn new(pane: Pane, accent: Hsla, child: impl IntoElement) -> Self {
        Self {
            pane,
            accent,
            child: child.into_any_element(),
        }
    }

    /// Coming in always focuses this way, not where the pane was left.
    pub fn entry(mut self, entry: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.pane.entry = Some(Rc::new(entry));
        self
    }
}

impl IntoElement for Region {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for Region {
    type RequestLayoutState = ();
    type PrepaintState = Option<Rc<Pane>>;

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
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Rc<Pane>> {
        // A pane with no room (a shut sidebar) is not on screen.
        if bounds.size.width <= gpui::px(0.) || bounds.size.height <= gpui::px(0.) {
            let _ = self.child.prepaint(window, cx);
            return None;
        }
        let pane = Rc::new(self.pane.clone());
        let span = SPANS.with(|spans| spans.borrow().last().copied());
        let index = PLACED.with(|placed| {
            let mut placed = placed.borrow_mut();
            if let Some(outer) = OPEN.with(|open| open.borrow().last().copied()) {
                if let Some(outer) = placed.get_mut(outer) {
                    outer.holds_panes = true;
                }
            }
            placed.push(Placed {
                window: window.window_handle().window_id(),
                pane: pane.clone(),
                bounds: Rect::of(bounds),
                span,
                depth: OPEN.with(|open| open.borrow().len()),
                holds_panes: false,
            });
            placed.len() - 1
        });
        OPEN.with(|open| open.borrow_mut().push(index));
        let _ = self.child.prepaint(window, cx);
        OPEN.with(|open| open.borrow_mut().pop());
        Some(pane)
    }

    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        pane: &mut Option<Rc<Pane>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
        // The ring on the pane the keyboard moved to (mock: 1px accent, inside the edge).
        let Some(pane) = pane.as_ref().filter(|_| KEYBOARD.with(Cell::get)) else {
            return;
        };
        let placed = placed_in(window);
        let mine =
            current(&placed, window, cx).is_some_and(|at| Rc::ptr_eq(&placed[at].pane, pane));
        if mine {
            window.paint_quad(gpui::outline(bounds, self.accent, gpui::BorderStyle::Solid));
        }
    }
}

/// The box a [Kind::Span] pane inside it counts as when reached sideways.
pub fn column(child: impl IntoElement) -> Column {
    Column {
        child: child.into_any_element(),
    }
}

pub struct Column {
    child: AnyElement,
}

impl IntoElement for Column {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for Column {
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
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        SPANS.with(|spans| spans.borrow_mut().push(Rect::of(bounds)));
        let _ = self.child.prepaint(window, cx);
        SPANS.with(|spans| spans.borrow_mut().pop());
    }

    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: f32, top: f32, right: f32, bottom: f32) -> Rect {
        Rect {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn panes_are_found_by_where_they_sit() {
        // Sidebar | chat column (transcript over composer) | panel (code over terminal).
        let sidebar = rect(0., 0., 240., 800.);
        let transcript = rect(240., 0., 900., 640.);
        let composer = rect(240., 640., 900., 800.);
        let code = rect(900., 0., 1400., 560.);
        let terminal = rect(900., 560., 1400., 800.);
        let centre = |r: Rect| ((r.left + r.right) / 2., (r.top + r.bottom) / 2.);
        let panes = [sidebar, transcript, composer, code, terminal];
        let go = |from: Rect, direction| {
            let others: Vec<Rect> = panes.iter().copied().filter(|pane| *pane != from).collect();
            next_pane(&others, from, centre(from), direction).map(|index| others[index])
        };
        assert_eq!(go(transcript, Direction::Down), Some(composer));
        assert_eq!(go(composer, Direction::Up), Some(transcript));
        assert_eq!(go(code, Direction::Down), Some(terminal));
        assert_eq!(go(terminal, Direction::Left), Some(composer));
        assert_eq!(go(code, Direction::Left), Some(transcript));
        assert_eq!(go(sidebar, Direction::Left), None);
        assert_eq!(go(terminal, Direction::Right), None);
        // A pane a hair behind the edge still counts as next to it.
        let touching = [rect(238., 0., 500., 800.)];
        assert_eq!(
            next_pane(&touching, sidebar, centre(sidebar), Direction::Right),
            Some(0)
        );
    }
}
